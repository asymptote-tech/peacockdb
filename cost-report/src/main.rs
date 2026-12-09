//! GPU-coverage & output-size report generator.
//!
//! Reads only committed goldens, so it runs in the CI CPU tier with no GPU and
//! no executor build:
//!   - PeacockDB Σout = the `peacockdb_cost=` total of a query's section of the
//!                      per-mode `.cost.txt`, at the last mode its cpu run is enabled at.
//!   - DuckDB Σout    = pipeline-breaker materialized bytes computed from the
//!                      `<q>.duckdb_cost.txt` profiling tree.
//!   - coverage       = what `testdata/cost-registry.csv` declares per mode, which
//!                      the suite's own link-time inventory verifies both ways.
//!
//! Both sides are deterministic, measured byte sums — NOT wall-clock cost, and
//! the two engines emit different plan trees, so the ratio is a provisional,
//! directional-only proxy (the report displays it, asserts nothing).
//!
//! Emits a self-contained HTML page (inline CSS, for GitHub Pages) and a compact
//! Markdown blob (for the upserted PR comment, keyed on [`SENTINEL`]). `--widget-md` writes
//! the comment's tables whole, for `scripts/ticket_widget.py`.
//!
//! Usage — the flags here are `FLAGS`, and a test holds the two to each other:
//!   cost-report [--testdata DIR] [--html FILE] [--site DIR]
//!               [--md FILE] [--widget-md FILE]
//!               [--pages-url URL] [--sha SHA] [--repo OWNER/REPO]
//!               [--generated-at TS] [--published]
//!               [--cost-diff --base REF|DIR --md-diff FILE]

mod variants;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// PeacockDB/DuckDB Σout ratio at or below this renders green; above gets the
/// light-red row highlight (🔴 in the markdown comment). Single configurable
/// threshold for both renderers — directional only; revisit as the models converge.
const RATIO_GREEN_MAX: f64 = 1.4;

const PAGES_URL_DEFAULT: &str = "https://asymptote-tech.github.io/peacockdb/";
const DEFAULT_REPO: &str = "asymptote-tech/peacockdb";
/// Hidden marker so CI can find-and-update its single PR comment in place.
const SENTINEL: &str = "<!-- peacockdb-cost-report -->";
/// The cost-regression gate fails CI only when a query's PeacockDB CPU Σout grows by MORE
/// than this many percent over base. Every increase is still a regression and still shows
/// 🔴; the tolerance only decides the exit code. Lane-split changes move Σout by a few bytes
/// of validity and offset padding without changing an answer, which is what this absorbs.
const REGRESSION_FAIL_PCT: u64 = 10;

/// Separate marker for the cost-regression gate widget, so it upserts as its own
/// PR comment independently of the coverage/ratio report above.
const DIFF_SENTINEL: &str = "<!-- peacockdb-cost-regression -->";

/// GitHub refuses an issue-comment body over this, with a 422 that reads as a permissions
/// problem rather than a size one. It is asserted against the REAL registry rather than a
/// fixture: the input grows by a row per query enabled, and growth is the failure.
const COMMENT_MAX_BYTES: usize = 65_536;

/// Every flag this binary accepts, and the only place they are listed.
///
/// The parse-time rejection below reads THIS array rather than repeating a name, so the
/// array cannot be right while the binary refuses something else — which is the bug it was
/// written for with an extra step in it. `every_workflow_flag_is_one_the_binary_accepts`
/// checks the workflow's invocations against it, in both directions: a caller passing a
/// flag that no longer exists, and a flag nothing passes any more.
const FLAGS: &[&str] = &[
    "--testdata", "--html", "--site", "--md", "--widget-md", "--md-diff", "--pages-url",
    "--published", "--sha", "--generated-at", "--repo", "--cost-diff", "--base",
];

/// The planning modes, in the fixed sequence every consumer reads them in: the
/// widget's three cells, and the `.result.txt` authority. Last enabled wins in both.
const MODES: [&str; 5] = [
    "tp1-single",
    "tp1-rowgroup",
    "tp4-single",
    "tp4-rowgroup",
    "tp4-sized",
];

/// The budget tier the execution goldens are written at, and so the
/// suffix their filenames carry.
const TIER: &str = "mini";

/// One row of `testdata/cost-registry.csv` — the widget's source of truth.
///
/// The CSV is verified against the test suite's own link-time inventory by the
/// registry tests in peacockdb-core (both directions), so a stale cell fails the
/// build rather than silently mis-rendering a tick here.
struct Registry {
    rows: Vec<RegistryRow>,
}

struct RegistryRow {
    dataset: String,
    query: String,
    states: BTreeMap<String, String>,
    /// "ok" | "fail" — whether `create_physical_plan` succeeds for this query.
    plan_status: String,
    features: Vec<String>,
    tickets: Vec<String>,
}

impl Registry {
    fn load(path: &Path) -> Registry {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("cannot read registry CSV {}: {e}", path.display()));
        let mut lines = text.lines();
        let cols = split_csv_line(lines.next().expect("registry CSV is empty"));
        let idx = |name: &str| -> usize {
            cols.iter()
                .position(|c| c == name)
                .unwrap_or_else(|| panic!("registry CSV has no {name:?} column"))
        };
        let (i_ds, i_q, i_feat, i_tick, i_ps) =
            (idx("dataset"), idx("query"), idx("features"), idx("tickets"), idx("plan_status"));
        // Every column the widget reads: the three groups at each of the five modes.
        let columns: Vec<String> = MODES
            .iter()
            .flat_map(|mode| {
                [ModeGroup::Plan, ModeGroup::Cpu, ModeGroup::Gpu]
                    .into_iter()
                    .map(|group| group.column(mode))
            })
            .collect();
        let mode_idx: Vec<(String, usize)> =
            columns.iter().map(|m| (m.clone(), idx(m))).collect();

        let mut rows = Vec::new();
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let f = split_csv_line(line);
            assert_eq!(f.len(), cols.len(), "registry CSV: ragged row: {line}");
            let states = mode_idx
                .iter()
                .map(|(m, i)| (m.clone(), f[*i].clone()))
                .collect();
            rows.push(RegistryRow {
                dataset: f[i_ds].to_string(),
                query: f[i_q].to_string(),
                states,
                plan_status: f[i_ps].to_string(),
                features: f[i_feat].split_whitespace().map(str::to_string).collect(),
                tickets: f[i_tick].split_whitespace().map(str::to_string).collect(),
            });
        }
        assert!(!rows.is_empty(), "registry CSV has no rows");
        Registry { rows }
    }

    fn for_dataset(&self, dataset: &str) -> impl Iterator<Item = &RegistryRow> {
        self.rows.iter().filter(move |r| r.dataset == dataset)
    }
}

/// One CSV line's fields, RFC 4180: a field may be quoted, and `""` inside quotes is one `"`.
/// The registry quotes an oracle spelling that has arguments; peacockdb-core's
/// `registry::split_csv_line` is the same rule, kept apart because this crate links nothing.
fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let field = fields.last_mut().expect("a field under construction");
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => fields.push(String::new()),
            _ => field.push(c),
        }
    }
    fields
}

/// Render a cell state as its glyph. `enabled` means the mode runs AND its result is
/// validated (golden or live oracle — both count); `skip` means it runs but nothing
/// checks the result, which is why it gets its own glyph rather than being folded
/// into either ✓ or ✗.
fn state_glyph(state: &str) -> &'static str {
    match state {
        "enabled" => "✓",
        "skip" => "~",
        "disabled" => "✗",
        _ => "—",
    }
}

struct Row {
    /// Underscore form as written in the tests/CSV (`q1`, `shuffle_stddev`).
    query: String,
    /// Query number when the name is `q<N>` — used for the numeric sort and the
    /// `q<n>.sql` link. `None` for the synthetic micro-queries (aggregate_groupby,
    /// mixed_join, …), which the spec requires the widget to include.
    n: Option<u32>,
    states: BTreeMap<String, String>,
    plan_status: String,
    features: Vec<String>,
    tickets: Vec<String>,
    duckdb: Option<u64>,
    /// The cost, and which mode's file it came from: the last mode in the sequence whose
    /// cpu execution is enabled, so a query enabled at four of five is priced at the
    /// fourth rather than at none.
    peacockdb: Option<(String, u64)>,
}

impl Row {
    /// Golden/SQL file stem: the CSV's underscore form maps to hyphenated paths.
    fn stem(&self) -> String {
        self.query.replace('_', "-")
    }

    fn state(&self, col: &str) -> &str {
        self.states.get(col).map(String::as_str).unwrap_or("na")
    }

    /// Whether `create_physical_plan` fails for this query, in which case no mode can plan
    /// it and the three cells are one statement rather than fifteen em-dashes.
    fn plan_failed(&self) -> bool {
        self.plan_status == "fail"
    }

    /// "Operational" for the summary line: the query runs on a device at some mode.
    fn operational(&self) -> bool {
        MODES
            .iter()
            .any(|mode| self.state(&ModeGroup::Gpu.column(mode)) == "enabled")
    }

    /// PeacockDB Σout / DuckDB Σout, at the mode the cost came from.
    fn ratio(&self) -> Option<f64> {
        let (_, peacock) = self.peacockdb.as_ref()?;
        let duckdb = self.duckdb?;
        (duckdb > 0).then(|| *peacock as f64 / duckdb as f64)
    }

    fn bucket(&self) -> &'static str {
        match self.ratio() {
            None => "grey",
            Some(r) if r <= RATIO_GREEN_MAX => "green",
            Some(_) => "red",
        }
    }

}

/// Where each query's `== <query>` section starts, per golden file: the line a
/// `#L<n>` anchor names. Keyed by the file stem, since a group and a mode name one file.
type SectionLines = BTreeMap<String, BTreeMap<String, usize>>;

struct Dataset {
    label: &'static str,
    total: usize,
    /// Repo-relative golden dir, e.g. "testdata/goldens/tpch.sf1" — used for cell links.
    canon_rel: &'static str,
    /// Repo-relative query-SQL dir, e.g. "testdata/tpch-queries" — used to link the
    /// Query column to each query's `q<n>.sql` source.
    query_rel: &'static str,
    rows: Vec<Row>,
    /// Read once per dataset rather than per cell: fifteen cells a row over a hundred rows
    /// would be two thousand opens of twenty files.
    section_lines: SectionLines,
}

impl Dataset {
    fn operational(&self) -> usize {
        self.rows.iter().filter(|r| r.operational()).count()
    }
}

/// Where golden files live, and how to link to them at a given commit.
struct Links {
    repo: String,
    sha: Option<String>,
    tickets: TicketIndex,
}

/// Which wiki file each ticket number's anchor lives in. Open work sits in `tickets.md` and
/// the milestone files under `tickets/`, and the rest in `archive/archived-tickets.md` — and a closed ticket keeps its registry cell, since
/// a `na` should say which decision it rests on, so the link has to follow the number rather
/// than assume the file. The id space is shared across every file, so a number is never two
/// things; where a move leaves one anchored twice, the first file [`TicketIndex::load`] reads
/// answers.
#[derive(Debug, Default, Clone)]
struct TicketIndex {
    /// Ticket number → the repo-relative file holding its anchor.
    files: BTreeMap<String, String>,
}

/// The number an anchor line declares, or `None` for a line that has none — including the
/// two pages' own prose about the convention, which spells the anchor with `tNN`.
fn anchor_number(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("<a id=\"t")?;
    let number: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!number.is_empty()).then_some(number)
}

/// The ticket numbers a wiki file anchors, each checked against the header it sits above.
/// Placement is the half existence cannot see: a header inserted above an existing anchor
/// takes that anchor's link, and both directions of an existence check still pass, since
/// every header has an anchor and every anchor a header. Stacked anchors are skipped past
/// rather than refused outright, so the one they resolve to is judged on the header it
/// actually reaches.
fn anchored_numbers(text: &str) -> Result<BTreeSet<String>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = BTreeSet::new();
    for (at, line) in lines.iter().enumerate() {
        let Some(number) = anchor_number(line) else {
            continue;
        };
        let header = lines[at + 1..]
            .iter()
            .find(|next| !next.trim().is_empty() && anchor_number(next).is_none());
        match header {
            Some(header) if names_ticket(header, &number) => {
                found.insert(number);
            }
            Some(header) => {
                return Err(format!(
                    "<a id=\"t{number}\"> resolves to {}, which is not #{number}",
                    header.trim()
                ));
            }
            None => return Err(format!("<a id=\"t{number}\"> has no header below it")),
        }
    }
    Ok(found)
}

/// Whether a header line is this ticket's own. The trailing digit check is what keeps
/// `### #17` from answering for `t170`.
fn names_ticket(header: &str, number: &str) -> bool {
    header
        .trim_start()
        .strip_prefix("### #")
        .and_then(|rest| rest.strip_prefix(number))
        .is_some_and(|tail| !tail.starts_with(|c: char| c.is_ascii_digit()))
}

impl TicketIndex {
    /// Every ticket file, by its anchors: every ticket carries `<a id="tNN">` wherever it
    /// lives, which is the same thing the links point at, and each above its own header. The
    /// milestone files are listed from the directory, so a new one needs no edit here.
    fn load(wiki: &Path) -> Self {
        let read = |path: &Path| -> String {
            std::fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("cost-report: cannot read {}: {e}", path.display());
                std::process::exit(1);
            })
        };
        let mut milestones: Vec<PathBuf> = std::fs::read_dir(wiki.join("tickets"))
            .map(|dir| {
                dir.filter_map(|entry| entry.ok().map(|entry| entry.path()))
                    .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
                    .collect()
            })
            .unwrap_or_default();
        milestones.sort();
        let relative = |path: &Path| -> String {
            let within = path.strip_prefix(wiki).unwrap_or(path);
            format!("llm-wiki/{}", within.display())
        };
        let mut files: Vec<PathBuf> = vec![wiki.join("tickets.md")];
        files.extend(milestones);
        files.push(wiki.join("archive/archived-tickets.md"));
        let mut index = Self::default();
        for path in &files {
            let numbers = anchored_numbers(&read(path)).unwrap_or_else(|misplaced| {
                eprintln!("cost-report: {}: {misplaced}", path.display());
                std::process::exit(1);
            });
            index.add(&relative(path), numbers);
        }
        index
    }

    /// Record a file's numbers, leaving any number an earlier file already holds.
    fn add<I: IntoIterator<Item = String>>(&mut self, file: &str, numbers: I) {
        for number in numbers {
            self.files.entry(number).or_insert_with(|| file.to_string());
        }
    }

    /// The repo-relative file a number resolves to, or `None` where no ticket file anchors it
    /// — which is a link to nowhere and is refused rather than rendered.
    fn path_for(&self, ticket: &str) -> Option<&str> {
        self.files.get(ticket).map(String::as_str)
    }
}

impl Links {
    /// `stem` is the hyphenated file stem (`q6`, `scan-limit`), so numbered and
    /// synthetic queries share one path builder.
    fn golden_url(&self, canon_rel: &str, stem: &str, ext: &str) -> Option<String> {
        let sha = self.sha.as_ref()?;
        Some(format!("https://github.com/{}/blob/{sha}/{canon_rel}/{stem}.{ext}", self.repo))
    }

    /// Link to a query's SQL source (`<query_rel>/<stem>.sql`) at the report's
    /// commit; `None` on dry runs (no sha), mirroring [`golden_url`]. The synthetic
    /// micro-queries have real .sql files too (aggregate-groupby.sql, …), so they
    /// link exactly like the numbered ones.
    fn query_url(&self, query_rel: &str, stem: &str) -> Option<String> {
        let sha = self.sha.as_ref()?;
        Some(format!("https://github.com/{}/blob/{sha}/{query_rel}/{stem}.sql", self.repo))
    }

    /// The same link with the commit abbreviated, for the PR comment alone.
    ///
    /// GitHub resolves a 7-character sha in a blob path exactly as it resolves the full one, so
    /// nothing is lost and 33 bytes a row are saved — and the comment is the one rendering with
    /// a hard byte cap. The HTML page keeps the full sha: it is addressable and archived, and
    /// has no cap to answer to. `freshness_line` abbreviates for display the same way.
    fn query_url_short(&self, query_rel: &str, stem: &str) -> Option<String> {
        let sha = self.sha.as_ref()?;
        let short = &sha[..sha.len().min(7)];
        Some(format!("https://github.com/{}/blob/{short}/{query_rel}/{stem}.sql", self.repo))
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let opt = |name: &str, default: &str| -> String {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
            .unwrap_or_else(|| default.to_string())
    };
    let env = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());

    let testdata = PathBuf::from(opt("--testdata", "testdata"));
    // The registry CSV lives beside the goldens it describes; --registry overrides
    // for out-of-tree runs.
    let registry_csv = PathBuf::from(opt(
        "--registry",
        testdata.join("cost-registry.csv").to_str().unwrap_or("testdata/cost-registry.csv"),
    ));
    let html_out = opt("--html", "cost_report.html");
    // When set, assemble the page-per-sha Pages site here instead of writing a
    // single --html file (master deploy); see `assemble_site`.
    let site = opt("--site", "");
    if let Some(bad) = args.iter().find(|a| a.starts_with("--") && !FLAGS.contains(&a.as_str())) {
        panic!("unknown flag {bad}: this binary accepts {FLAGS:?}");
    }
    let md_out = opt("--md", "");
    let widget_md_out = opt("--widget-md", "");
    let md_diff_out = opt("--md-diff", "");
    let pages_url = opt("--pages-url", PAGES_URL_DEFAULT);
    let published = args.iter().any(|a| a == "--published");

    // Code version the report was generated from, for golden + query cell links.
    // Degrades to plain (unlinked) cells when unavailable (e.g. a local dry run).
    // Resolved before the cost-diff branch so its Query column can link too.
    let sha = if let Some(s) = args.iter().position(|a| a == "--sha").and_then(|i| args.get(i + 1)) {
        Some(s.clone())
    } else {
        env("GITHUB_SHA")
    };
    let repo = opt("--repo", &env("GITHUB_REPOSITORY").unwrap_or_else(|| DEFAULT_REPO.to_string()));
    // The wiki sits beside the testdata tree, so an out-of-tree run finds both or neither.
    let wiki = testdata
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("llm-wiki");
    let links = Links {
        repo,
        sha,
        tickets: TicketIndex::load(&wiki),
    };

    // Cost-regression gate (separate mode): diff this tree's .cost.txt totals
    // against a base, render a per-query change widget, and exit non-zero on any
    // regression. Self-contained — does not build the coverage report below.
    if args.iter().any(|a| a == "--cost-diff") {
        run_cost_diff(
            &testdata,
            &opt("--base", ""),
            &opt("--html", "cost_diff.html"),
            &md_diff_out,
            &links,
        );
        return;
    }

    // Render-time UTC, supplied by CI (`date -u '+%Y-%m-%d %H:%M UTC'`) so the bin
    // stays std-only (no date crate). Omitted on local dry runs → no freshness line.
    let generated_at = args
        .iter()
        .position(|a| a == "--generated-at")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .or_else(|| env("COST_REPORT_GENERATED_AT"));

    // Coverage comes from the committed registry CSV, verified against the test
    // suite's link-time inventory by peacockdb-core's registry tests.
    let registry = Registry::load(&registry_csv);
    // A ticket a row names must resolve to a file that has its anchor. Rendering a link
    // to nowhere is the silent half of the failure the archive's own header warns about,
    // so it is checked once here rather than discovered by a reader clicking it.
    let unresolved: BTreeSet<&String> = registry
        .rows
        .iter()
        .flat_map(|row| row.tickets.iter())
        .filter(|ticket| links.tickets.path_for(ticket).is_none())
        .collect();
    if !unresolved.is_empty() {
        eprintln!(
            "cost-report: {} ticket(s) named in the registry are anchored in no ticket file \
             (llm-wiki/tickets.md, llm-wiki/tickets/*.md, \
             llm-wiki/archive/archived-tickets.md): {}",
            unresolved.len(),
            unresolved.into_iter().cloned().collect::<Vec<_>>().join(", ")
        );
        std::process::exit(1);
    }

    let datasets = all_datasets(&testdata, &registry);

    let freshness = freshness_line(links.sha.as_deref(), generated_at.as_deref());

    if site.is_empty() {
        let html = render_html(&datasets, &pages_url, &links, generated_at.as_deref(), None);
        std::fs::write(&html_out, &html).unwrap_or_else(|e| panic!("write {html_out}: {e}"));
        eprintln!("wrote {html_out}");
    } else {
        assemble_site(Path::new(&site), &datasets, &pages_url, &links, generated_at.as_deref(), links.sha.as_deref());
        eprintln!("assembled page-per-sha site at {site}/");
    }

    if !widget_md_out.is_empty() {
        let tables = render_markdown(Markdown::Whole, &datasets, &pages_url, published, &links, None);
        std::fs::write(&widget_md_out, &tables).unwrap_or_else(|e| panic!("write {widget_md_out}: {e}"));
        eprintln!("wrote {widget_md_out}");
    }
    let md = render_markdown(Markdown::Comment, &datasets, &pages_url, published, &links, freshness.as_deref());
    assert!(
        md.len() <= COMMENT_MAX_BYTES,
        "the comment is {} bytes against the {COMMENT_MAX_BYTES}-byte cap — GitHub refuses the \
         body with a 422 that reads as a permissions error",
        md.len()
    );
    if md_out.is_empty() {
        print!("{md}");
    } else {
        std::fs::write(&md_out, &md).unwrap_or_else(|e| panic!("write {md_out}: {e}"));
        eprintln!("wrote {md_out}");
    }
}

/// Every dataset the widget renders, in the order it renders them.
///
/// One list: `main` and the tests read this, so a dataset the page shows and the cap guard
/// does not measure — or the other way round — cannot happen. The labels are the display
/// names, which is why they are not `test_support::CORPUS_DATASETS`' keys: this crate does
/// not link peacockdb-core.
fn all_datasets(testdata: &Path, registry: &Registry) -> Vec<Dataset> {
    vec![
        build_dataset("TPC-H", "testdata/goldens/tpch.sf1", "testdata/tpch-queries", &testdata.join("goldens/tpch.sf1"), registry, "tpch"),
        build_dataset("TPC-DS", "testdata/goldens/tpcds.sf1", "testdata/tpcds-queries", &testdata.join("goldens/tpcds.sf1"), registry, "tpcds"),
        build_dataset("pbench", "testdata/goldens/pbench.sf1", "testdata/pbench-queries", &testdata.join("goldens/pbench.sf1"), registry, "pbench"),
    ]
}

fn build_dataset(
    label: &'static str,
    canon_rel: &'static str,
    query_rel: &'static str,
    canon: &Path,
    registry: &Registry,
    dataset_key: &str,
) -> Dataset {
    // Each golden carries its own explicit total footer (peacockdb_cost= /
    // duckdb_cost=), the single source of truth for that side's number. PeacockDB's is
    // Σ multiplier × the category lines above it (`cost_model.conf`); DuckDB's per-node
    // materialized values are its breakdown. We read only the footer (`read_total`).
    // Rows come from the registry CSV, not a 1..=N range, so the synthetic
    // micro-queries (aggregate_groupby, mixed_join, …) appear alongside the numbered
    // ones as the spec requires. Numbered queries sort first, by number.
    let mut rows: Vec<Row> = registry
        .for_dataset(dataset_key)
        .map(|r| {
            let n = r
                .query
                .strip_prefix('q')
                .and_then(|d| d.parse::<u32>().ok());
            let stem = r.query.replace('_', "-");
            Row {
                query: r.query.clone(),
                n,
                states: r.states.clone(),
                plan_status: r.plan_status.clone(),
                features: r.features.clone(),
                tickets: r.tickets.clone(),
                duckdb: read_total(&canon.join(format!("{stem}.duckdb_cost.txt")), "duckdb_cost="),
                peacockdb: peacockdb_cost(canon, &r.states, &stem),
            }
        })
        .collect();
    rows.sort_by(|a, b| match (a.n, b.n) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.query.cmp(&b.query),
    });
    // `total` is the number of registry rows for this dataset, NOT a hardcoded
    // 22/99: the registry includes the synthetic micro-queries, so the denominator
    // must describe the table, not the numbered-query count.
    let total = rows.len();
    Dataset { label, total, canon_rel, query_rel, rows, section_lines: section_lines(canon) }
}

/// The line each query's section opens on, for every golden a cell links at.
/// A blob view cannot address a section by name but it can address a line, and landing on the
/// file is landing at the top of one holding twenty sections today and ninety-nine after the
/// rollout — which is not the distinction the widget is for.
fn section_lines(canon: &Path) -> SectionLines {
    let mut all = BTreeMap::new();
    for mode in MODES {
        for stem in [format!("{mode}.plans"), format!("{mode}-{TIER}.cpu")] {
            let Ok(text) = std::fs::read_to_string(canon.join(format!("{stem}.txt"))) else {
                continue;
            };
            let lines = text
                .lines()
                .enumerate()
                .filter_map(|(at, line)| line.strip_prefix("== ").map(|q| (q.to_string(), at + 1)))
                .collect();
            all.insert(stem, lines);
        }
    }
    all
}

/// This query's engine cost: the section it has in the last mode's `.cost.txt`
/// whose cpu cell is enabled. `None` where no mode is enabled, or where the section carries
/// a marker rather than a run — a skipped section has no total, and rendering nothing is
/// what says so.
fn peacockdb_cost(
    canon: &Path,
    states: &BTreeMap<String, String>,
    stem: &str,
) -> Option<(String, u64)> {
    let mode = MODES.iter().rev().find(|mode| {
        let column = format!("cpu_{}", mode.replace('-', "_"));
        states.get(&column).map(String::as_str) == Some("enabled")
    })?;
    let text = std::fs::read_to_string(canon.join(format!("{mode}-{TIER}.cost.txt"))).ok()?;
    let total = entry_total(&text, stem)?;
    Some((mode.to_string(), total))
}

/// The explicit total carried by a golden's footer line (`<key><n>`), e.g.
/// `peacockdb_cost=`/`duckdb_cost=`. `None` if the file is absent OR the footer
/// is missing — so a footerless/malformed golden renders grey (—), never a false
/// green 0.
fn read_total(path: &Path, key: &str) -> Option<u64> {
    read_total_str(&std::fs::read_to_string(path).ok()?, key)
}

/// `Some(value)` iff `key` appears on some line; `None` if it's absent.
fn read_total_str(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| l.find(key).map(|_| field(l, key)))
}

/// The digit run immediately after the first `key` on `line` (0 if absent).
fn field(line: &str, key: &str) -> u64 {
    match line.find(key) {
        Some(pos) => line[pos + key.len()..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or(0),
        None => 0,
    }
}

fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.2} {}", UNITS[i])
    }
}

fn ratio_or_dash(r: Option<f64>) -> String {
    r.map(|r| format!("{r:.2}")).unwrap_or_else(|| "—".to_string())
}

/// A byte-cost table cell: linked to its golden when the value and a link both
/// exist, plain text otherwise (no broken links on dry runs / missing goldens).
fn cost_cell_html(value: Option<u64>, url: Option<String>) -> String {
    match (value, url) {
        (Some(v), Some(u)) => format!("<a href=\"{u}\">{}</a>", fmt_bytes(v)),
        (Some(v), None) => fmt_bytes(v),
        (None, _) => "—".to_string(),
    }
}

fn cost_cell_md(value: Option<u64>, url: Option<String>) -> String {
    match (value, url) {
        (Some(v), Some(u)) => format!("<a href=\"{u}\">{}</a>", fmt_bytes(v)),
        (Some(v), None) => fmt_bytes(v),
        (None, _) => "—".to_string(),
    }
}

/// PeacockDB Σout cell: the cost total, then "plan"/"cost" links to the `.cpu.txt`
/// (per-node tree) and `.cost.txt` (cost components) goldens. Links render only
/// when the value AND a sha-based URL exist (plain bytes on dry runs / no sha);
/// a missing value is an em-dash, never a link.
fn peacock_cell_html(value: Option<u64>, plan_url: Option<String>, cost_url: Option<String>) -> String {
    let Some(v) = value else { return "—".to_string() };
    let mut links = Vec::new();
    if let Some(u) = plan_url {
        links.push(format!("<a href=\"{u}\">plan</a>"));
    }
    if let Some(u) = cost_url {
        links.push(format!("<a href=\"{u}\">cost</a>"));
    }
    if links.is_empty() {
        fmt_bytes(v)
    } else {
        format!("{} ({})", fmt_bytes(v), links.join(", "))
    }
}

fn peacock_cell_md(value: Option<u64>, plan_url: Option<String>, cost_url: Option<String>) -> String {
    let Some(v) = value else { return "—".to_string() };
    let mut links = Vec::new();
    // HTML anchors, not markdown links — this cell lands inside a raw <td>.
    if let Some(u) = plan_url {
        links.push(format!("<a href=\"{u}\">plan</a>"));
    }
    if let Some(u) = cost_url {
        links.push(format!("<a href=\"{u}\">cost</a>"));
    }
    if links.is_empty() {
        fmt_bytes(v)
    } else {
        format!("{} ({})", fmt_bytes(v), links.join(", "))
    }
}

/// One execution-mode `<td>`: five glyphs, one per mode, in the fixed sequence. A row carries
/// three of these — plan, cpu, gpu — and the renderers replace all three with one `colspan=3`
/// cell where the query does not plan at all, that being a fact about the whole row.
///
/// Five glyphs in one cell rather than fifteen columns of one glyph each, which would set
/// their own min-content width and push the table into horizontal scroll. An enabled glyph
/// links to the file its mode's section lives in: a blob view cannot address a section by
/// name, so the link lands on the file and the reader finds the `== <query>` header — which
/// is also where a refusal is, so an enabled query and a refused one link to the same place.
fn mode_cell_html(r: &Row, links: &Links, d: &Dataset, group: ModeGroup) -> String {
    if all_enabled(r, group) {
        // One heavier tick, linked at the first mode's golden as the five would have been.
        let first = MODES[0];
        let stem = group.file(first);
        let at = d
            .section_lines
            .get(&stem)
            .and_then(|lines| lines.get(&r.stem()))
            .map(|line| format!("#L{line}"))
            .unwrap_or_default();
        let tick = "<span class=\"all\" title=\"all five modes\">\u{2713}</span>";
        return match links.golden_url(d.canon_rel, &stem, "txt") {
            Some(url) => format!("<td class=\"mode\"><a href=\"{url}{at}\">{tick}</a></td>"),
            None => format!("<td class=\"mode\">{tick}</td>"),
        };
    }
    let glyphs: Vec<String> = MODES
        .iter()
        .map(|mode| {
            let state = r.state(&group.column(mode));
            let glyph = state_glyph(state);
            let stem = group.file(mode);
            let at = d
                .section_lines
                .get(&stem)
                .and_then(|lines| lines.get(&r.stem()))
                .map(|line| format!("#L{line}"))
                .unwrap_or_default();
            match (state == "enabled", links.golden_url(d.canon_rel, &stem, "txt")) {
                (true, Some(url)) => {
                    format!("<a href=\"{url}{at}\" title=\"{mode}\">{glyph}</a>")
                }
                _ => format!("<span title=\"{mode}\">{glyph}</span>"),
            }
        })
        .collect();
    format!("<td class=\"mode\">{}</td>", glyphs.join(""))
}

/// Whether every one of the five modes is enabled for this group — the one state a reader
/// scanning the widget wants to skip past, so it gets one mark instead of five.
fn all_enabled(r: &Row, group: ModeGroup) -> bool {
    MODES
        .iter()
        .all(|mode| r.state(&group.column(mode)) == "enabled")
}

fn mode_cell_md(r: &Row, group: ModeGroup) -> String {
    if all_enabled(r, group) {
        // A heavier mark rather than a larger one: the comment's HTML table strips font sizes,
        // so the only way a cell can read differently is a different character.
        return "\u{2714}".to_string();
    }
    MODES
        .iter()
        .map(|mode| state_glyph(r.state(&group.column(mode))))
        .collect::<Vec<_>>()
        .join("")
}

/// Which of the three things a mode cell reports, and what each reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ModeGroup {
    Plan,
    Cpu,
    Gpu,
}

impl ModeGroup {
    /// The csv column for this group at one mode. Composed rather than looked up, and the
    /// mode set is the one table above: an unlisted mode has no column to compose.
    fn column(self, mode: &str) -> String {
        let suffix = mode.replace('-', "_");
        match self {
            ModeGroup::Plan => suffix,
            ModeGroup::Cpu => format!("cpu_{suffix}"),
            ModeGroup::Gpu => format!("gpu_{suffix}"),
        }
    }

    /// The file stem a cell links at: the plan golden for planning, the per-mode execution
    /// golden for both engines — the device asserts against what the cpu wrote, so they
    /// read one file.
    fn file(self, mode: &str) -> String {
        match self {
            ModeGroup::Plan => format!("{mode}.plans"),
            _ => format!("{mode}-{TIER}.cpu"),
        }
    }
}

/// Query-column cell: the `q<n>` label linked to its SQL source when a URL exists
/// (sha present), plain `q<n>` otherwise (dry run) — mirrors the golden-link cells.
fn query_cell_html(name: &str, url: Option<String>) -> String {
    match url {
        Some(u) => format!("<a href=\"{u}\">{name}</a>"),
        None => name.to_string(),
    }
}

/// Feature codes as small chips. Empty renders as an em-dash rather than a blank
/// cell, so "no features" is visibly deliberate.
fn features_html(features: &[String]) -> String {
    if features.is_empty() {
        return "—".to_string();
    }
    features
        .iter()
        .map(|f| format!("<span class=\"chip\">{f}</span>"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Ticket links into the wiki (GitHub issues are retired; the wiki is the registry). Each
/// ticket carries an `<a id="tNN">` anchor wherever it lives, so `#tNN` is stable even when
/// a title is reworded — and which file it lives in comes from [`TicketIndex`], since a
/// closed ticket keeps its registry cell and moves to the archive. Bare numbers in the CSV;
/// `--repo` keeps forks linking to their own copy.
fn ticket_link(t: &str, links: &Links) -> String {
    let path = links.tickets.path_for(t).unwrap_or_else(|| {
        // Unreachable after the startup gate; if it ever is reached, a dead link is the
        // one outcome worse than no report.
        eprintln!("cost-report: ticket #{t} is in no ticket file");
        std::process::exit(1);
    });
    format!(
        "<a href=\"https://github.com/{}/blob/master/{path}#t{t}\">#{t}</a>",
        links.repo
    )
}

fn tickets_html(tickets: &[String], links: &Links) -> String {
    if tickets.is_empty() {
        return "—".to_string();
    }
    tickets.iter().map(|t| ticket_link(t, links)).collect::<Vec<_>>().join(" ")
}

/// Tickets as bare text, for the PR comment. Each anchor costs about 90 bytes against the
/// four-byte number, and the comment is over its cap by twice over — the numbers stay
/// greppable and the artifact is where a reader clicks.
fn tickets_plain(tickets: &[String]) -> String {
    if tickets.is_empty() {
        return "—".to_string();
    }
    tickets.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ")
}

/// NOTE: emits an HTML anchor, not markdown `[text](url)`. The comment's table is
/// raw HTML (needed for colspan + <sub>), and GitHub does NOT process markdown link
/// syntax inside raw HTML block elements — it would render the brackets literally.
fn query_cell_md(name: &str, url: Option<String>) -> String {
    match url {
        Some(u) => format!("<a href=\"{u}\">{name}</a>"),
        None => name.to_string(),
    }
}

/// Visible "regenerated each run" marker for the upserted PR comment (and HTML
/// header). Needs both the commit and a render timestamp; omitted otherwise.
fn freshness_line(sha: Option<&str>, generated_at: Option<&str>) -> Option<String> {
    let sha = sha?;
    let at = generated_at?;
    let short = &sha[..sha.len().min(7)];
    Some(format!("♻️ _Cost report regenerated for `{short}` at {at}_"))
}

/// `nav_prefix`: `Some(p)` adds a "latest · all reports" nav whose links are
/// relative to `p` (`""` on the site root `index.html`, `"../"` on a per-sha page);
/// `None` (standalone / PR / dry run) omits the nav, since those pages aren't part
/// of the published page-per-sha site.
fn render_html(
    datasets: &[Dataset],
    pages_url: &str,
    links: &Links,
    generated_at: Option<&str>,
    nav_prefix: Option<&str>,
) -> String {
    let mut s = String::new();
    s.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">");
    s.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    s.push_str("<title>PeacockDB GPU coverage report</title><style>");
    s.push_str(
        "body{font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;margin:2rem;color:#1b1f23;}\
         h1{font-size:1.5rem;}h2{margin-top:2rem;font-size:1.2rem;}\
         .summary{font-size:1.05rem;background:#f6f8fa;border:1px solid #d0d7de;border-radius:6px;padding:.6rem .9rem;}\
         table{border-collapse:collapse;width:100%;margin-top:.5rem;}\
         th,td{border:1px solid #d0d7de;padding:.35rem .6rem;text-align:left;font-variant-numeric:tabular-nums;}\
         th{background:#f6f8fa;}td.num{text-align:right;}\
         tr.green td:first-child{border-left:4px solid #1a7f37;}\
         tr.red td:first-child{border-left:4px solid #cf222e;}\
         tr.grey td:first-child{border-left:4px solid #8c959f;}\
         tr.green{background:#e9f7ee;}tr.red{background:#ffe0e0;}tr.grey{background:#f3f4f6;color:#57606a;}\
         .foot{margin-top:1.5rem;color:#57606a;font-size:.85rem;}\
         td.mode{text-align:center;white-space:nowrap;font-variant-numeric:normal;}\
         td.mode .all{font-size:1.5em;line-height:1;}\
         /* The 4 mode headers are the widest thing in their columns by far — the \
            data cells below them are a single glyph — so they, not the data, set \
            those columns' min-content width and pushed the table into horizontal \
            scrolling. Shrinking just these headers narrows all four columns. */\
         th.modeh{font-size:.72rem;letter-spacing:-.01em;}\
         /* Same reasoning for the features column: its width is set by the longest \
            single chip (an unbreakable token), so the cell font is what controls it. */\
         td.feat{font-size:.68rem;}\
         /* The synthetic micro-queries (aggregate_groupby, shuffle_stddev, …) are \
            long unbreakable tokens, unlike the q<N> names, so they alone set the \
            Query column's min-content width. Shrinking just those keeps the numbered \
            rows at full size. Row::number is None for exactly this set. */\
         td.micro{font-size:.72rem;}\
         /* Both Sigma-out columns, header and values: byte counts are the widest \
            numeric cells and are reference data, not the headline. */\
         th.sigma,td.sigma{font-size:.72rem;}\
         /* merged plan-status cell spanning the 4 mode columns */\
         td.span{font-size:.75rem;color:#57606a;font-style:italic;}\
         .chip{display:inline-block;background:#eef2f6;border:1px solid #d0d7de;border-radius:10px;\
               padding:0 .4rem;font-size:.95em;color:#38434f;margin:.05rem 0;}\
         .legend{margin-top:.6rem;color:#57606a;font-size:.85rem;}\
         .caveat{margin-top:.8rem;background:#fff8c5;border:1px solid #d4a72c;border-radius:6px;padding:.6rem .9rem;font-size:.9rem;}",
    );
    s.push_str("</style></head><body>");
    s.push_str("<h1>PeacockDB GPU coverage &amp; output-size report</h1>");

    if let Some(p) = nav_prefix {
        let _ = write!(
            s,
            "<p class=\"foot\"><a href=\"{p}index.html\">latest</a> · <a href=\"{p}history.html\">all reports</a></p>"
        );
    }

    let mut summary = String::new();
    for d in datasets {
        let _ = write!(summary, "{}: {}/{} GPU-operational. ", d.label, d.operational(), d.total);
    }
    let _ = write!(s, "<p class=\"summary\">{}</p>", summary.trim_end());

    if let (Some(sha), Some(at)) = (links.sha.as_deref(), generated_at) {
        let _ = write!(s, "<p class=\"foot\">Generated from {} at {at}</p>", &sha[..sha.len().min(7)]);
    }

    s.push_str(
        "<p class=\"caveat\"><strong>Provisional proxy, not execution cost.</strong> Both columns are \
         deterministic, measured byte sums — not wall-clock time. <em>PeacockDB Σout</em> = Σ per-operator \
         output bytes (Arrow logical size), a forwarder (merge, union, interleave) at nothing, as DuckDB's \
         streaming operators are. <em>DuckDB Σout</em> = bytes materialized at pipeline breakers; \
         joins now count both inputs + their own output (aligned with PeacockDB), and a TABLE_SCAN counts \
         bytes_read from storage <em>plus</em> its post-filter output (mirroring PeacockDB's split scan + filter). \
         <strong>Remaining structural skew → red rows on selective queries:</strong> PeacockDB does NOT push \
         predicates into the read — the source reads every projected row of the surviving row groups and a \
         separate filter node applies the predicate, whereas DuckDB prunes and filters inline in TABLE_SCAN. \
         So the peacockdb scan output stays full-size while DuckDB's is post-filter — a real, explainable \
         efficiency gap (no scan-level pushdown), not noise. \
         (Also: group-by still counts buffered input on DuckDB vs output on PeacockDB.) The ratio is \
         <strong>directional only</strong>, to be replaced by a proper cost model; it asserts nothing and gates nothing.</p>",
    );

    s.push_str(
        "<p class=\"legend\"><strong>Mode columns</strong> come from \
         <code>testdata/cost-registry.csv</code>, which is verified against the test suite's own \
         link-time inventory (both directions) — a tick here means a test really exists. \
         <strong>✓</strong> enabled (result validated, by golden or live oracle) · \
         <strong>~</strong> skip (runs, result NOT validated) · \
         <strong>✗</strong> disabled (deliberately off — see Tickets) · \
         <strong>—</strong> n/a (mode does not apply to this query). Each cell is five \
         glyphs, one per mode: <em>plan</em> is whether that mode plans the query, \
         <em>cpu</em> and <em>gpu</em> whether it runs and is checked on that engine.</p>",
    );
    let _ = write!(
        s,
        "<p class=\"legend\">Mode order within a cell: {}.</p>",
        MODES.join(", ")
    );

    for d in datasets {
        // Three cells of five glyphs rather than fifteen columns of one.
        let _ = write!(
            s,
            "<h2>{}</h2><table><tr><th>Query</th>\
             <th class=\"modeh\">plan</th><th class=\"modeh\">cpu</th><th class=\"modeh\">gpu</th>\
             <th class=\"sigma\">PeacockDB Σout</th><th class=\"sigma\">DuckDB Σout</th><th>Ratio</th>\
             <th>Features</th><th>Tickets</th></tr>",
            d.label
        );
        for r in &d.rows {
            let stem = r.stem();
            let cost = r.peacockdb.as_ref().map(|(_, total)| *total);
            let cost_url = r.peacockdb.as_ref().and_then(|(mode, _)| {
                links.golden_url(d.canon_rel, &format!("{mode}-{TIER}"), "cost.txt")
            });
            let dk_url = r.duckdb.and_then(|_| links.golden_url(d.canon_rel, &stem, "duckdb_cost.txt"));
            let modes = if r.plan_failed() {
                "<td class=\"mode span\" colspan=\"3\">plan ✗</td>".to_string()
            } else {
                format!(
                    "{}{}{}",
                    mode_cell_html(r, links, d, ModeGroup::Plan),
                    mode_cell_html(r, links, d, ModeGroup::Cpu),
                    mode_cell_html(r, links, d, ModeGroup::Gpu)
                )
            };
            let _ = write!(
                s,
                "<tr class=\"{}\"><td{}>{}</td>{}<td class=\"num sigma\">{}</td>\
                 <td class=\"num sigma\">{}</td><td class=\"num\">{}</td><td class=\"feat\">{}</td><td>{}</td></tr>",
                r.bucket(),
                if r.n.is_none() { " class=\"micro\"" } else { "" },
                query_cell_html(&r.query, links.query_url(d.query_rel, &stem)),
                modes,
                peacock_cell_html(cost, None, cost_url),
                cost_cell_html(r.duckdb, dk_url),
                ratio_or_dash(r.ratio()),
                features_html(&r.features),
                tickets_html(&r.tickets, links),
            );
        }
        s.push_str("</table>");
    }

    let _ = write!(
        s,
        "<p class=\"foot\">Ratio = PeacockDB Σout / DuckDB Σout (directional only, see above); \
         green &le; {RATIO_GREEN_MAX}, red &gt; {RATIO_GREEN_MAX}, grey = skipped or no PeacockDB \
         size. <a href=\"{pages_url}\">{pages_url}</a></p>",
    );
    s.push_str("</body></html>");
    s
}

/// The "Full report" reference for the PR comment. Pre-deploy (PR runs) the
/// Pages site has nothing for this change, so render plain pending text instead
/// of a live link that would 404; on the deploying master run, a live link.
fn full_report_ref(published: bool, pages_url: &str) -> String {
    if published {
        format!("[Full report]({pages_url})")
    } else {
        "Full report _(published on merge to master)_".to_string()
    }
}

/// What a markdown rendering is for. The PR comment is held under GitHub's body cap, so it
/// drops the Features column and shows pbench as its summary line (#258). `--widget-md` writes
/// the whole tables, which `ticket_widget.py` lays `testdata/report.html` out from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Markdown {
    Comment,
    Whole,
}

impl Markdown {
    /// Whether this rendering gives `d` a table. The comment gives pbench its summary line.
    fn tables(self, d: &Dataset) -> bool {
        self == Markdown::Whole || d.label != "pbench"
    }
}

fn render_markdown(
    shape: Markdown,
    datasets: &[Dataset],
    pages_url: &str,
    published: bool,
    links: &Links,
    freshness: Option<&str>,
) -> String {
    let mut s = String::new();
    s.push_str(SENTINEL);
    s.push('\n');

    // Every anchor but the query cell's is dropped from the comment: hundreds of them at
    // ~98 bytes of markup each approach the 65,536-byte body cap. The mode and cost cells
    // are rendered unlinked here; the artifact keeps all of them.

    let mut summary = String::new();
    for d in datasets {
        let _ = write!(summary, "{} {}/{}", d.label, d.operational(), d.total);
        if !std::ptr::eq(d, datasets.last().unwrap()) {
            summary.push_str(", ");
        }
    }
    let _ = write!(
        s,
        "**PeacockDB GPU coverage & output-size report** — {summary} GPU-operational. {}\n",
        full_report_ref(published, pages_url)
    );
    if let Some(f) = freshness {
        let _ = write!(s, "{f}\n");
    }
    s.push('\n');

    for d in datasets {
        if !shape.tables(d) {
            let _ = write!(
                s,
                "**pbench** — {}/{} GPU-operational; its rows are on the full report. {}\n\n",
                d.operational(),
                d.total,
                full_report_ref(published, pages_url)
            );
            continue;
        }
        // The html's table in what markdown allows: no row background, so the ratio cell
        // carries the flag, and no hover, so the mode order is above the table. The comment
        // drops the Features column; `Whole` keeps it, and the html always has it.
        let _ = write!(
            s,
            "<details><summary>{} — {}/{} GPU-operational</summary>\n\n",
            d.label,
            d.operational(),
            d.total
        );
        let _ = write!(
            s,
            "<sub>Each cell is five glyphs, one per mode, in order: {}.</sub>\n\n",
            MODES.join(", ")
        );
        s.push_str(concat!(
            "<table>\n<tr><th>Query</th><th><sub>plan</sub></th><th><sub>cpu</sub></th>",
            "<th><sub>gpu</sub></th><th><sub>PeacockDB \u{3a3}out</sub></th>",
            "<th><sub>DuckDB \u{3a3}out</sub></th><th>Ratio</th>"
        ));
        if shape == Markdown::Whole {
            s.push_str("<th><sub>Features</sub></th>");
        }
        s.push_str("<th>Tickets</th></tr>\n");
        for r in &d.rows {
            let stem = r.stem();
            let cost = r.peacockdb.as_ref().map(|(_, total)| *total);
            let ratio_cell = match r.bucket() {
                "red" => format!("{} 🔴", ratio_or_dash(r.ratio())),
                _ => ratio_or_dash(r.ratio()),
            };
            let modes = if r.plan_failed() {
                "<td colspan=\"3\"><sub>plan ✗</sub></td>".to_string()
            } else {
                // No `<sub>` on the three mode cells: eleven bytes a cell, thirty-three a row,
                // and they are the content the comment exists for — a reader scans the glyphs
                // and reads the rest only where they say to. The `<sub>` wrappers stay on the
                // cells that carry a number.
                format!(
                    "<td>{}</td><td>{}</td><td>{}</td>",
                    mode_cell_md(r, ModeGroup::Plan),
                    mode_cell_md(r, ModeGroup::Cpu),
                    mode_cell_md(r, ModeGroup::Gpu)
                )
            };
            let _ = write!(
                s,
                "<tr><td>{}</td>{}<td><sub>{}</sub></td><td><sub>{}</sub></td><td>{}</td>{}<td>{}</td></tr>\n",
                match r.n {
                    None => format!("<sub>{}</sub>", query_cell_md(&r.query, links.query_url_short(d.query_rel, &stem))),
                    Some(_) => query_cell_md(&r.query, links.query_url_short(d.query_rel, &stem)),
                },
                modes,
                peacock_cell_md(cost, None, None),
                cost_cell_md(r.duckdb, None),
                ratio_cell,
                match shape {
                    Markdown::Comment => String::new(),
                    Markdown::Whole if r.features.is_empty() => "<td><sub>—</sub></td>".to_string(),
                    Markdown::Whole => format!("<td><sub>{}</sub></td>", r.features.join(" ")),
                },
                tickets_plain(&r.tickets),
            );
        }
        s.push_str("</table>\n</details>\n\n");
    }
    let _ = write!(
        s,
        "_🔴 = ratio > {RATIO_GREEN_MAX} (PeacockDB Σout over {RATIO_GREEN_MAX}× DuckDB). Σout = measured \
         output bytes, a forwarder (merge, union, interleave) at nothing; DuckDB side counts bytes \
         materialized at pipeline breakers. The two engines emit different plan trees, so the ratio is \
         a **provisional, directional-only** proxy — not a comparable \
         execution cost — and asserts nothing._\n"
    );
    s
}

// --- page-per-sha Pages site (ticket #77) -----------------------------------
/// Assemble the page-per-sha site under `dir` (master deploy):
///   `<dir>/index.html`        latest report (this run)
///   `<dir>/<sha>/index.html`  this run, addressable by commit
///   `<dir>/history.tsv`       manifest, newest-first: `<sha>\t<generated_at>`
///   `<dir>/history.html`      rendered history index, newest-first
///
/// Prior `<sha>/` pages and `history.tsv` are pre-seeded into `dir` from the live
/// site by the CI step (the Pages deploy replaces the whole site, so carrying them
/// forward is what keeps old reports reachable). With no `sha` (local dry run) only
/// `index.html` is written.
fn assemble_site(
    dir: &Path,
    datasets: &[Dataset],
    pages_url: &str,
    links: &Links,
    generated_at: Option<&str>,
    sha: Option<&str>,
) {
    std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("create {}: {e}", dir.display()));
    let root = render_html(datasets, pages_url, links, generated_at, Some(""));
    std::fs::write(dir.join("index.html"), &root).unwrap_or_else(|e| panic!("write index.html: {e}"));

    let Some(sha) = sha else { return };
    let per_sha = render_html(datasets, pages_url, links, generated_at, Some("../"));
    let sha_dir = dir.join(sha);
    std::fs::create_dir_all(&sha_dir).unwrap_or_else(|e| panic!("create {}: {e}", sha_dir.display()));
    std::fs::write(sha_dir.join("index.html"), &per_sha).unwrap_or_else(|e| panic!("write {sha}/index.html: {e}"));

    let prior = std::fs::read_to_string(dir.join("history.tsv")).unwrap_or_default();
    let manifest = update_history(&prior, sha, generated_at.unwrap_or(""));
    std::fs::write(dir.join("history.tsv"), serialize_history(&manifest)).unwrap_or_else(|e| panic!("write history.tsv: {e}"));
    std::fs::write(dir.join("history.html"), render_history(&manifest)).unwrap_or_else(|e| panic!("write history.html: {e}"));
}

/// Parse the `<sha>\t<generated_at>` manifest (newest-first), skipping blank lines.
fn parse_history(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (sha, at) = l.split_once('\t').unwrap_or((l, ""));
            (sha.trim().to_string(), at.trim().to_string())
        })
        .collect()
}

/// Prepend `(sha, at)` newest-first, dropping any prior entry for the same sha (a
/// re-run of a commit moves to the front carrying its new timestamp).
fn update_history(prior: &str, sha: &str, at: &str) -> Vec<(String, String)> {
    let mut out = vec![(sha.to_string(), at.to_string())];
    out.extend(parse_history(prior).into_iter().filter(|(s, _)| s != sha));
    out
}

fn serialize_history(manifest: &[(String, String)]) -> String {
    let mut s = manifest.iter().map(|(sha, at)| format!("{sha}\t{at}")).collect::<Vec<_>>().join("\n");
    s.push('\n');
    s
}

/// Self-contained history index: every report newest-first, linking to `<sha>/`.
fn render_history(manifest: &[(String, String)]) -> String {
    let mut s = String::new();
    s.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">");
    s.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    s.push_str("<title>PeacockDB cost report history</title><style>");
    s.push_str(
        "body{font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;margin:2rem;color:#1b1f23;}\
         h1{font-size:1.4rem;}ul{line-height:1.7;}code{background:#f6f8fa;padding:.1rem .3rem;border-radius:4px;}\
         .foot{margin-top:1.5rem;color:#57606a;font-size:.85rem;}",
    );
    s.push_str("</style></head><body>");
    s.push_str("<h1>PeacockDB cost report — history</h1>");
    s.push_str("<p class=\"foot\"><a href=\"index.html\">latest</a></p><ul>");
    for (i, (sha, at)) in manifest.iter().enumerate() {
        let short = &sha[..sha.len().min(7)];
        let when = if at.is_empty() { String::new() } else { format!(" — {at}") };
        let latest = if i == 0 { " <em>(latest)</em>" } else { "" };
        let _ = write!(s, "<li><a href=\"{sha}/index.html\"><code>{short}</code></a>{when}{latest}</li>");
    }
    s.push_str("</ul></body></html>");
    s
}

// --- cost-regression gate (cost-diff mode) ----------------------------------
/// One query's PeacockDB CPU cost (`peacockdb_cost=` total) between base and PR.
struct DiffRow {
    label: String,
    old: u64,
    new: u64,
}

impl DiffRow {
    /// Any increase. Shown 🔴; fails the gate only past `REGRESSION_FAIL_PCT`.
    fn is_regression(&self) -> bool {
        self.new > self.old
    }
    /// An increase of more than `REGRESSION_FAIL_PCT` percent, in exact integers. Growth from
    /// a zero base has no percentage and always fails.
    fn fails_gate(&self) -> bool {
        self.is_regression()
            && (self.old == 0
                || u128::from(self.new) * 100 > u128::from(self.old) * u128::from(100 + REGRESSION_FAIL_PCT))
    }
    fn is_improvement(&self) -> bool {
        self.new < self.old
    }
    fn changed(&self) -> bool {
        self.new != self.old
    }
    /// `(new - old) / old * 100`. `None` when `old == 0` (delta undefined — shown
    /// as "—"); classification still uses the exact integer compare above.
    fn delta_pct(&self) -> Option<f64> {
        (self.old != 0).then(|| (self.new as f64 - self.old as f64) / self.old as f64 * 100.0)
    }
}

/// Pure comparison seam (unit-testable with no git/fs): one row per query present
/// in BOTH maps, sorted by label. A query missing from `old` (no baseline — a new
/// query, or a base that predates the .cost.txt goldens) is omitted, never counted
/// as a regression — this is what stops the introducing PR from self-failing.
fn cost_diff(old: &BTreeMap<String, u64>, new: &BTreeMap<String, u64>) -> Vec<DiffRow> {
    let mut rows: Vec<DiffRow> = new
        .iter()
        .filter_map(|(label, &n)| old.get(label).map(|&o| DiffRow { label: label.clone(), old: o, new: n }))
        .collect();
    rows.sort_by(|a, b| a.label.cmp(&b.label));
    rows
}

fn fmt_delta(pct: Option<f64>) -> String {
    pct.map(|p| format!("{p:+.2}%")).unwrap_or_else(|| "—".to_string())
}

/// Display label for one section of a per-mode `.cost.txt`: the query and the mode, because
/// the number belongs to the pair. Taking the filename's first dot-segment here would label
/// every one of a file's queries with the mode.
fn section_label(rel: &Path, query: &str) -> String {
    let dataset = rel.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).unwrap_or("?");
    let file = rel.file_name().and_then(|s| s.to_str()).unwrap_or("?");
    let mode = file.strip_suffix(".cost.txt").unwrap_or(file);
    format!("{dataset}/{query} {mode}")
}

/// The queries a `.cost.txt` holds in `== <query>` sections, in file order, with each
/// section's body.
///
/// cost-report reads the convention rather than the test side's parser: its `[dependencies]`
/// is empty on purpose, so it builds in seconds in the cpu tier, and depending on the
/// executor crate to share fifteen lines would trade that for nothing. What keeps the two
/// readers honest is a committed fixture both of their tests read.
fn cost_sections(text: &str) -> Vec<(String, String)> {
    let mut sections: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        match line.strip_prefix("== ") {
            Some(header) => sections.push((header.to_string(), String::new())),
            None => {
                if let Some((_, body)) = sections.last_mut() {
                    body.push_str(line);
                    body.push('\n');
                }
            }
        }
    }
    sections
}

/// Link a diff-widget label (`<dataset>.sfN/q<n>`, e.g. `tpch.sf1/q1`) to its query
/// SQL at the report's commit. `None` when there's no sha, the label doesn't parse,
/// or the query isn't a numbered `q<n>` (synthetic goldens degrade to plain text).
fn diff_query_url(links: &Links, label: &str) -> Option<String> {
    let (dataset, query) = label.split_once('/')?;
    // A per-mode label is `<dataset>/<query> <mode>`, and the link is the query's.
    let query = query.split_whitespace().next().unwrap_or(query);
    let bench = dataset.split('.').next()?; // "tpch.sf1" -> "tpch"
    let n: u32 = query.strip_prefix('q')?.parse().ok()?;
    links.query_url(&format!("testdata/{bench}-queries"), &format!("q{n}"))
}

fn diff_query_cell_html(links: &Links, label: &str) -> String {
    match diff_query_url(links, label) {
        Some(u) => format!("<a href=\"{u}\">{label}</a>"),
        None => label.to_string(),
    }
}

fn diff_query_cell_md(links: &Links, label: &str) -> String {
    match diff_query_url(links, label) {
        Some(u) => format!("[{label}]({u})"),
        None => label.to_string(),
    }
}

/// One comparable number: what to call it, where it lives, and which section of that file
/// it is when the file holds every query at one mode.
struct CostEntry {
    label: String,
    path: PathBuf,
    /// What `git show <ref>:<repo path>` reads for the base side.
    repo_path: String,
    /// Which `== <query>` section of that file the number is.
    section: String,
}

/// Walk the working tree's `.cost.txt` goldens, one entry per comparable number.
///
/// A golden holds every query in sections, so it is one FILE and many numbers. Reading it
/// as one would take whichever query's total came first and label it with the mode: a real
/// number from an arbitrary query, rendered confidently, gating the build.
fn collect_cost_goldens(testdata: &Path) -> Vec<CostEntry> {
    let mut out = Vec::new();
    for sub in ["goldens/tpch.sf1", "goldens/tpcds.sf1", "goldens/pbench.sf1"] {
        let dir = testdata.join(sub);
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.to_str().map(|s| s.ends_with(".cost.txt")).unwrap_or(false) {
                continue;
            }
            // A variant's costs are held to the written plan's, not to its own base: an
            // enabling task moves every one of them.
            let file = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
            if variants::golden_name(file).is_some_and(|name| name.variant != variants::WRITTEN) {
                continue;
            }
            let rel = Path::new(sub).join(path.file_name().unwrap());
            let repo_path = format!("{}/{}", testdata.display(), rel.display());
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let sections = cost_sections(&text);
            // Every golden is sectioned. One that is not would contribute nothing here and
            // say nothing about it, so it is an error rather than a silent omission.
            assert!(!sections.is_empty(), "{} has no `== <query>` section", path.display());
            for (query, _) in sections {
                out.push(CostEntry {
                    label: section_label(&rel, &query),
                    path: path.clone(),
                    repo_path: repo_path.clone(),
                    section: query,
                });
            }
        }
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

/// The total of one entry, from the text of the file it lives in.
fn entry_total(text: &str, section: &str) -> Option<u64> {
    cost_sections(text)
        .into_iter()
        .find(|(name, _)| name == section)
        .and_then(|(_, body)| read_total_str(&body, "peacockdb_cost="))
}

/// Base-side `.cost.txt` total. `base` is a directory (read `<base>/goldens/…`) or
/// else a git ref (`git show <base>:<repo path>`). `None` when the file is absent
/// in the base → that query has no baseline and is omitted by [`cost_diff`].
fn base_total(base: &str, repo_path: &str, testdata: &Path, section: &str) -> Option<u64> {
    let base_dir = Path::new(base);
    if base_dir.is_dir() {
        // repo_path is "<testdata>/goldens/…"; strip the testdata prefix to re-root
        // it under the base dir.
        let rel = Path::new(repo_path).strip_prefix(testdata).unwrap_or(Path::new(repo_path));
        return entry_total(&std::fs::read_to_string(base_dir.join(rel)).ok()?, section);
    }
    let out = std::process::Command::new("git").args(["show", &format!("{base}:{repo_path}")]).output().ok()?;
    if !out.status.success() {
        return None; // not in base → no baseline
    }
    // The same reader as the directory arm. This arm once dropped `section` and read the
    // whole file, so every section was baselined against whichever query sorts first — the
    // diff then reported swings in both directions and neither was a cost change.
    entry_total(&String::from_utf8_lossy(&out.stdout), section)
}

/// Self-contained HTML artifact: only CHANGED queries, green row = improvement,
/// red row = regression (same row classes as the coverage report).
fn render_diff_html(rows: &[DiffRow], links: &Links) -> String {
    let changed: Vec<&DiffRow> = rows.iter().filter(|r| r.changed()).collect();
    let regr = changed.iter().filter(|r| r.is_regression()).count();
    let failing = changed.iter().filter(|r| r.fails_gate()).count();
    let impr = changed.iter().filter(|r| r.is_improvement()).count();
    let mut s = String::new();
    s.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">");
    s.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    s.push_str("<title>PeacockDB CPU cost change vs base</title><style>");
    s.push_str(
        "body{font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;margin:2rem;color:#1b1f23;}\
         h1{font-size:1.4rem;}table{border-collapse:collapse;max-width:680px;margin-top:.5rem;}\
         th,td{border:1px solid #d0d7de;padding:.35rem .6rem;text-align:left;font-variant-numeric:tabular-nums;}\
         th{background:#f6f8fa;}td.num{text-align:right;}\
         tr.green{background:#e9f7ee;}tr.red{background:#ffe0e0;}\
         tr.green td:first-child{border-left:4px solid #1a7f37;}tr.red td:first-child{border-left:4px solid #cf222e;}\
         .foot{margin-top:1.2rem;color:#57606a;font-size:.85rem;}",
    );
    s.push_str("</style></head><body>");
    s.push_str("<h1>PeacockDB CPU cost change vs base</h1>");
    let _ = write!(s, "<p>{impr} improvement(s), {regr} regression(s), {failing} over the {REGRESSION_FAIL_PCT}% gate.</p>");
    if changed.is_empty() {
        s.push_str("<p>No PeacockDB CPU cost change across compared queries.</p></body></html>");
        return s;
    }
    s.push_str("<table><tr><th>Query</th><th>Base Σout</th><th>PR Σout</th><th>Δ%</th></tr>");
    for r in &changed {
        let cls = if r.is_regression() { "red" } else { "green" };
        let _ = write!(
            s,
            "<tr class=\"{cls}\"><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
            diff_query_cell_html(links, &r.label),
            fmt_bytes(r.old),
            fmt_bytes(r.new),
            fmt_delta(r.delta_pct()),
        );
    }
    let _ = write!(s, "</table><p class=\"foot\">Σout = Σ per-operator output bytes, forwarders at nothing (PeacockDB CPU cost). \
        Every increase is a regression and shows red; CI fails only on an increase of more than \
        {REGRESSION_FAIL_PCT}% (exact integer compare). New queries with no base .cost.txt are omitted.</p></body></html>");
    s
}

/// PR-comment markdown: only CHANGED queries, 🔴 regression / 🟢 improvement (GitHub
/// comments can't set a row background — same marker convention as the ratio report).
fn render_diff_markdown(rows: &[DiffRow], links: &Links) -> String {
    let changed: Vec<&DiffRow> = rows.iter().filter(|r| r.changed()).collect();
    let regr = changed.iter().filter(|r| r.is_regression()).count();
    let failing = changed.iter().filter(|r| r.fails_gate()).count();
    let impr = changed.iter().filter(|r| r.is_improvement()).count();
    let mut s = String::new();
    s.push_str(DIFF_SENTINEL);
    s.push('\n');
    if changed.is_empty() {
        s.push_str("**PeacockDB CPU cost gate** — ✅ no cost change vs base across compared queries.\n");
        return s;
    }
    let verdict = if failing > 0 {
        format!(" — 🔴 **build failing**: {failing} over the {REGRESSION_FAIL_PCT}% gate")
    } else if regr > 0 {
        format!(" — ✅ every regression within the {REGRESSION_FAIL_PCT}% gate")
    } else {
        " — ✅".to_string()
    };
    let _ = write!(s, "**PeacockDB CPU cost gate** — {impr} improvement(s), {regr} regression(s) vs base{verdict}\n\n");
    s.push_str("| Query | Base Σout | PR Σout | Δ% |\n|---|---:|---:|---:|\n");
    for r in &changed {
        let mark = if r.is_regression() { "🔴" } else { "🟢" };
        let _ = write!(
            s,
            "| {} | {} | {} | {mark} {} |\n",
            diff_query_cell_md(links, &r.label),
            fmt_bytes(r.old),
            fmt_bytes(r.new),
            fmt_delta(r.delta_pct()),
        );
    }
    let _ = write!(
        s,
        "\n_🔴 regression (PeacockDB CPU Σout increased); CI fails only on an increase of more than \
         {REGRESSION_FAIL_PCT}%. 🟢 improvement. Exact integer byte-sum compare. New queries with no base \
         .cost.txt are omitted (never a regression)._\n"
    );
    s
}

/// Drive the gate: build the PR (working-tree) and base cost maps, render the
/// widget (always), write the artifacts, and exit non-zero iff ≥1 regression is over
/// `REGRESSION_FAIL_PCT`. With no resolvable base (e.g. a master run), every query is
/// omitted → 0 regressions → clean exit 0.
fn run_cost_diff(testdata: &Path, base: &str, html_out: &str, md_out: &str, links: &Links) {
    let goldens = collect_cost_goldens(testdata);
    let mut new_map = BTreeMap::new();
    let mut old_map = BTreeMap::new();
    for entry in &goldens {
        let text = std::fs::read_to_string(&entry.path).unwrap_or_default();
        if let Some(n) = entry_total(&text, &entry.section) {
            new_map.insert(entry.label.clone(), n);
        }
        if !base.is_empty() {
            if let Some(o) = base_total(base, &entry.repo_path, testdata, &entry.section)
            {
                old_map.insert(entry.label.clone(), o);
            }
        }
    }

    let rows = cost_diff(&old_map, &new_map);
    let regressions = rows.iter().filter(|r| r.is_regression()).count();
    let failing = rows.iter().filter(|r| r.fails_gate()).count();

    // Render ALWAYS; the exit-code decision is separate from rendering.
    std::fs::write(html_out, render_diff_html(&rows, links)).unwrap_or_else(|e| panic!("write {html_out}: {e}"));
    eprintln!("wrote {html_out}");
    let md = render_diff_markdown(&rows, links);
    if md_out.is_empty() {
        print!("{md}");
    } else {
        std::fs::write(md_out, &md).unwrap_or_else(|e| panic!("write {md_out}: {e}"));
        eprintln!("wrote {md_out}");
    }

    let changed = rows.iter().filter(|r| r.changed()).count();
    eprintln!(
        "cost-diff: {} compared, {changed} changed, {regressions} regression(s), {failing} over {REGRESSION_FAIL_PCT}%",
        rows.len()
    );
    if failing > 0 {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dry-run `Links` (no sha), the shape every cell falls back to when the
    /// report is generated without a commit: `golden_url` yields None, so glyphs and
    /// costs render as plain text. Tests that assert bare glyph output use this.
    fn dry_links() -> Links {
        Links { repo: "o/r".to_string(), sha: None, tickets: TicketIndex::default() }
    }

    /// Build a Row for tests. `modes` maps each mode column to its state; anything
    /// unlisted defaults to "na".
    fn test_row(query: &str, modes: &[(&str, &str)], duckdb: Option<u64>) -> Row {
        let mut states = BTreeMap::new();
        for mode in MODES {
            for group in [ModeGroup::Plan, ModeGroup::Cpu, ModeGroup::Gpu] {
                states.insert(group.column(mode), "na".to_string());
            }
        }
        for (k, v) in modes {
            states.insert(k.to_string(), v.to_string());
        }
        Row {
            query: query.to_string(),
            n: query.strip_prefix('q').and_then(|d| d.parse::<u32>().ok()),
            states,
            plan_status: "ok".to_string(),
            features: vec![],
            tickets: vec![],
            duckdb,
            peacockdb: None,
        }
    }

    /// The glyph mapping is the whole visual contract of the widget, so pin it.
    /// `skip` must NOT collapse into ✓ or ✗ — it means "ran, result unvalidated",
    /// which is exactly the state a reader must be able to distinguish from a
    /// verified pass.
    #[test]
    fn state_glyphs_are_distinct_and_total() {
        assert_eq!(state_glyph("enabled"), "✓");
        assert_eq!(state_glyph("skip"), "~");
        assert_eq!(state_glyph("disabled"), "✗");
        assert_eq!(state_glyph("na"), "—");
        // Anything unrecognized renders as na rather than panicking mid-report...
        assert_eq!(state_glyph("bogus"), "—");
        // ...but the four real states must all differ.
        let g: Vec<&str> = ["enabled", "skip", "disabled", "na"].iter().map(|s| state_glyph(s)).collect();
        let uniq: BTreeSet<&&str> = g.iter().collect();
        assert_eq!(uniq.len(), 4, "glyphs collide: {g:?}");
    }

    #[test]
    fn ticket_and_feature_cells_render_links_and_dashes() {
        let links = links_with_tickets(&["103"], &[]);
        assert_eq!(tickets_html(&[], &links), "—");
        assert_eq!(features_html(&[]), "—");
        let t = tickets_html(&["103".to_string()], &links);
        assert!(t.contains("llm-wiki/tickets.md#t103"), "{t}");
        assert!(t.contains(">#103<"), "{t}");
        assert!(features_html(&["stddev_var".to_string()]).contains("stddev_var"));
    }

    /// The committed two-section sample, read here and by the test side's parser. Whichever
    /// of the two stops agreeing with the convention goes red on its own.
    const SECTIONED: &str = include_str!("../../testdata/fixtures/sectioned-cost.txt");

    #[test]
    fn a_sectioned_cost_golden_yields_one_total_per_query() {
        let sections = cost_sections(SECTIONED);
        assert_eq!(
            sections.iter().map(|(q, _)| q.as_str()).collect::<Vec<_>>(),
            ["q6", "q14"]
        );
        assert_eq!(entry_total(SECTIONED, "q6"), Some(54_772_928));
        assert_eq!(entry_total(SECTIONED, "q14"), Some(28_000_000));
        assert_eq!(
            entry_total(SECTIONED, "q99"),
            None,
            "a query it does not hold"
        );
    }

    /// The two arms of `base_total` return the same total for the same section.
    ///
    /// The git arm dropped `section` and read the whole file, so every section of a per-mode
    /// `.cost.txt` was baselined against whichever query sorts first — a swing in both
    /// directions that was never a cost change. `the_per_file_reader_misses_a_second_section
    /// _that_moved` below already proves that reader blind; this asserts the caller stopped
    /// using it.
    #[test]
    fn both_base_arms_read_the_same_section_of_a_multi_section_file() {
        let repo_rel = "testdata/goldens/tpch.sf1/tp4-sized-mini.cost.txt";
        let out = std::process::Command::new("git")
            .args(["show", &format!("HEAD:{repo_rel}")])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("git show");
        assert!(out.status.success(), "{repo_rel} is not in HEAD");
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let sections = cost_sections(&text);
        assert!(sections.len() > 1, "a single-section file cannot show the difference");
        let query = sections.last().expect("a section").0.clone();
        assert_ne!(query, sections[0].0, "the last section must not be the first");

        // The directory arm, over a copy of exactly what the git arm reads.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/base-arms-test");
        let file = dir.join("goldens/tpch.sf1/tp4-sized-mini.cost.txt");
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&file, &text).expect("write");

        let testdata = Path::new("testdata");
        let from_dir = base_total(dir.to_str().expect("utf8"), repo_rel, testdata, &query);
        let from_git = base_total("HEAD", repo_rel, testdata, &query);
        assert_eq!(from_dir, from_git, "the two arms disagree on {query}");
        assert!(from_dir.is_some(), "neither arm found {query}");
        assert_ne!(
            from_git,
            read_total_str(&text, "peacockdb_cost="),
            "{query} must not share a total with the file's first section, or this proves nothing"
        );
    }

    /// first `peacockdb_cost=` is unmoved and is the only one a per-file read sees.
    #[test]
    fn the_per_file_reader_misses_a_second_section_that_moved() {
        let moved = SECTIONED.replace("peacockdb_cost=28000000", "peacockdb_cost=99000000");
        assert_eq!(
            read_total_str(SECTIONED, "peacockdb_cost="),
            read_total_str(&moved, "peacockdb_cost="),
            "the per-file reader sees the same number before and after"
        );
        assert_ne!(
            entry_total(SECTIONED, "q14"),
            entry_total(&moved, "q14"),
            "and the section reader sees the move"
        );
    }

    /// The label carries the query AND the mode, since the number belongs to the pair —
    /// and the query link still resolves off it.
    #[test]
    fn a_section_label_names_the_query_and_the_mode() {
        let rel = std::path::Path::new("goldens/tpch.sf1/tp4-sized-mini.cost.txt");
        let label = section_label(rel, "q6");
        assert_eq!(label, "tpch.sf1/q6 tp4-sized-mini");
        let links = links_with_tickets(&[], &[]);
        assert_eq!(diff_query_url(&links, &label), None, "no sha, no link");
    }

    fn links_with_tickets(open: &[&str], archived: &[&str]) -> Links {
        let numbers = |list: &[&str]| list.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let mut tickets = TicketIndex::default();
        tickets.add("llm-wiki/tickets.md", numbers(open));
        tickets.add("llm-wiki/archive/archived-tickets.md", numbers(archived));
        Links {
            repo: "asymptote-tech/peacockdb".into(),
            sha: None,
            tickets,
        }
    }

    /// A closed ticket keeps its registry cell and moves file, so the link has to follow
    /// it. The two files are told apart by which one holds the anchor, never by the
    /// number — an archived number links into the archive and an open one does not.
    ///
    /// The numbers are examples and have to stay one open and one archived; this one builds
    /// its own index, so it goes red only if the LINKING breaks, while its sibling below
    /// reads the wiki and goes red when a ticket is archived.
    #[test]
    fn an_archived_ticket_links_into_the_archive() {
        let links = links_with_tickets(&["170"], &["103"]);
        let archived = tickets_html(&["103".to_string()], &links);
        assert!(
            archived.contains("llm-wiki/archive/archived-tickets.md#t103"),
            "{archived}"
        );
        assert!(archived.contains(">#103<"), "{archived}");
        // The open one is unmoved by the archive existing.
        let open = tickets_html(&["170".to_string()], &links);
        assert!(open.contains("llm-wiki/tickets.md#t170"), "{open}");
    }

    /// Placement, which the case above cannot see: it asserts `170` resolves, and it passed
    /// while #170's anchor sat above #177's header. Built from strings rather than from the
    /// wiki, so the red case is reachable without an edit to `tickets.md` that would then
    /// have to be undone.
    #[test]
    fn an_anchor_must_sit_above_its_own_header() {
        let numbers = |text: &str| {
            anchored_numbers(text).map(|found| found.into_iter().collect::<Vec<_>>())
        };
        let placed = "<a id=\"t170\"></a>\n### #170 — a ticket\n\nbody\n\n\
                      <a id=\"t177\"></a>\n\n### #177 — another\n";
        assert_eq!(
            numbers(placed),
            Ok(vec!["170".to_string(), "177".to_string()]),
            "an anchor above its own header loads, blank lines between them or not"
        );
        // The shape that shipped: #177 inserted above #170's anchor, so every link to
        // #t170 landed on #177. The inner anchor is skipped past rather than refused, so
        // the error names the header #170 actually reached.
        let stacked = numbers("<a id=\"t170\"></a>\n<a id=\"t177\"></a>\n### #177 — another\n")
            .expect_err("a header that is not the anchor's own is refused");
        assert!(stacked.contains("t170") && stacked.contains("#177"), "{stacked}");
        // A prefix is not a match, or #17 would answer for #170.
        assert!(numbers("<a id=\"t170\"></a>\n### #17 — a ticket\n").is_err());
        assert!(numbers("<a id=\"t17\"></a>\n### #170 — a ticket\n").is_err());
        // An anchor with nothing under it resolves to nowhere, which is the same defect.
        assert!(numbers("<a id=\"t170\"></a>\n\n").is_err());
        // The convention as the two pages describe it in prose is not an anchor.
        assert_eq!(numbers("each ticket carries an `<a id=\"tNN\">` anchor\n"), Ok(vec![]));
    }

    /// A query DataFusion cannot plan says so once, rather than in fifteen em-dashes.
    /// No query in the registry is plan-ok-but-nothing-enabled, so the other arm is what
    /// every other row exercises.
    #[test]
    fn a_query_that_does_not_plan_merges_its_three_mode_cells() {
        let mut failed = test_row("q27", &[("gpu_tp4_sized", "enabled")], None);
        failed.plan_status = "fail".to_string();
        let d = sample_dataset();
        let html = render_html(&[d], "u", &dry_links(), None, None);
        assert!(!html.contains("plan ✗"), "the fixture row plans: {html}");

        let one = Dataset { rows: vec![failed], ..sample_dataset() };
        let html = render_html(&[one], "u", &dry_links(), None, None);
        assert!(html.contains("colspan=\"3\"") && html.contains("plan ✗"), "{html}");
        // Plan failure dominates an enabled cell: that combination is itself a bug and
        // must read as ✗ rather than as coverage.
        assert!(!html.contains("<td class=\"mode\">"), "no per-mode cells: {html}");
    }

    /// The Query column shrinks ONLY the non-numeric names, in both renders.
    #[test]
    fn micro_query_names_render_small() {
        assert!(test_row("shuffle_stddev", &[], None).n.is_none());
        assert!(test_row("q1", &[], None).n.is_some());
    }

    #[test]
    fn read_total_reads_footer_and_none_when_absent() {
        // cost-report reads the explicit footer total, not the per-node breakdown.
        let cpu = "GpuLoadParquet: ..., output_bytes=58, output_rows=6\npeacockdb_cost=12345\n";
        assert_eq!(read_total_str(cpu, "peacockdb_cost="), Some(12345));
        let duck = "TABLE_SCAN: output_bytes=240, materialized=2640, bytes_read_est=2400\nduckdb_cost=98765\n";
        assert_eq!(read_total_str(duck, "duckdb_cost="), Some(98765));
        // Missing footer → None (grey/—), NOT Some(0) (which would be a false green).
        assert_eq!(read_total_str(cpu, "duckdb_cost="), None);
        assert_eq!(read_total_str("", "peacockdb_cost="), None);
    }

    #[test]
    fn cost_cells_link_only_when_value_and_url_present() {
        let v = Some(43_308_088u64);
        let url = Some("https://x/blob/abc/testdata/goldens/tpch.sf1/tp4-sized-mini.cpu.txt".to_string());
        assert!(cost_cell_html(v, url.clone()).starts_with("<a href="));
        assert!(cost_cell_md(v, url).starts_with("<a href="));
        // value but no sha/url → plain text, no link.
        assert_eq!(cost_cell_html(v, None), "41.30 MB");
        assert_eq!(cost_cell_md(v, None), "41.30 MB");
        // missing value → em-dash, never a link.
        assert_eq!(cost_cell_html(None, Some("u".into())), "—");
        assert_eq!(cost_cell_md(None, Some("u".into())), "—");
    }

    #[test]
    fn full_report_ref_pending_on_pr_live_on_master() {
        let url = "https://asymptote-tech.github.io/peacockdb/";
        let pr = full_report_ref(false, url);
        assert!(!pr.contains(url));
        assert!(pr.to_lowercase().contains("master"));
        assert_eq!(full_report_ref(true, url), format!("[Full report]({url})"));
    }

    #[test]
    fn freshness_line_needs_both_sha_and_time() {
        assert_eq!(
            freshness_line(Some("d9bc04f1abc"), Some("2026-06-16 18:38 UTC")),
            Some("♻️ _Cost report regenerated for `d9bc04f` at 2026-06-16 18:38 UTC_".to_string())
        );
        assert_eq!(freshness_line(None, Some("t")), None);
        assert_eq!(freshness_line(Some("abc"), None), None);
        // sha shorter than 7 chars must not panic.
        assert_eq!(freshness_line(Some("abc"), Some("t")), Some("♻️ _Cost report regenerated for `abc` at t_".to_string()));
    }

    #[test]
    fn bucket_threshold_is_1_4() {
        let row = |p: u64, d: Option<u64>| {
            let mut r = test_row("q1", &[("cpu_tp4_sized", "enabled")], d);
            r.peacockdb = Some(("tp4-sized".to_string(), p));
            r
        };
        assert_eq!(row(14, Some(10)).bucket(), "green"); // ratio 1.4 → green (≤)
        assert_eq!(row(141, Some(100)).bucket(), "red"); // ratio 1.41 → red
        assert_eq!(row(14, None).bucket(), "grey"); // no duckdb number → grey
    }

    #[test]
    fn peacock_cell_renders_plan_and_cost_links() {
        let plan = Some("https://x/tp4-sized-mini.cpu.txt".to_string());
        let cost = Some("https://x/tp4-sized-mini.cost.txt".to_string());
        let html = peacock_cell_html(Some(43_308_088), plan.clone(), cost.clone());
        assert!(html.contains(">plan</a>") && html.contains(">cost</a>") && html.starts_with("41.30 MB ("));
        let md = peacock_cell_md(Some(43_308_088), plan, cost);
        // HTML anchors: the comment's table is raw HTML, where markdown link
        // syntax would render literally as brackets.
        assert!(md.contains("<a href=\"https://x/tp4-sized-mini.cpu.txt\">plan</a>"), "{md}");
        assert!(md.contains("<a href=\"https://x/tp4-sized-mini.cost.txt\">cost</a>"), "{md}");
        assert!(md.starts_with("41.30 MB ("));
        // value but no urls (dry run) → plain bytes, no links.
        assert_eq!(peacock_cell_html(Some(43_308_088), None, None), "41.30 MB");
        assert_eq!(peacock_cell_md(Some(43_308_088), None, None), "41.30 MB");
        // missing value → em-dash regardless of urls.
        assert_eq!(peacock_cell_html(None, Some("u".into()), Some("v".into())), "—");
        assert_eq!(peacock_cell_md(None, Some("u".into()), Some("v".into())), "—");
    }

    #[test]
    fn history_prepends_newest_first_and_dedups_sha() {
        let prior = "old1\t2026-06-20 10:00\nold2\t2026-06-19 09:00\n";
        let m = update_history(prior, "new", "2026-06-23 12:00");
        assert_eq!(m[0], ("new".to_string(), "2026-06-23 12:00".to_string()));
        assert_eq!(m.len(), 3);
        // re-running an existing sha moves it to the front with the new timestamp,
        // never duplicating it.
        let m2 = update_history(&serialize_history(&m), "old1", "2026-06-24 08:00");
        assert_eq!(m2[0], ("old1".to_string(), "2026-06-24 08:00".to_string()));
        assert_eq!(m2.iter().filter(|(s, _)| s == "old1").count(), 1);
        assert_eq!(m2.len(), 3);
        // parse/serialize roundtrip is stable.
        assert_eq!(parse_history(&serialize_history(&m2)), m2);
    }

    fn map(pairs: &[(&str, u64)]) -> BTreeMap<String, u64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn cost_diff_classifies_and_omits_no_baseline() {
        let old = map(&[("a", 100), ("b", 100), ("c", 100)]);
        // a improves, b regresses, c unchanged, d is brand-new (no baseline).
        let new = map(&[("a", 80), ("b", 120), ("c", 100), ("d", 50)]);
        let rows = cost_diff(&old, &new);
        assert_eq!(rows.len(), 3); // d omitted — no base entry
        assert!(rows.iter().all(|r| r.label != "d"));
        let a = rows.iter().find(|r| r.label == "a").unwrap();
        assert!(a.is_improvement() && a.changed() && !a.is_regression());
        assert_eq!(a.delta_pct(), Some(-20.0));
        let b = rows.iter().find(|r| r.label == "b").unwrap();
        assert!(b.is_regression() && b.changed());
        assert_eq!(b.delta_pct(), Some(20.0));
        let c = rows.iter().find(|r| r.label == "c").unwrap();
        assert!(!c.changed() && !c.is_regression() && !c.is_improvement());
    }

    #[test]
    fn regression_count_drives_exit_decision() {
        // Mixed (1 improvement, 1 regression, 1 unchanged) → exactly 1 regression.
        let rows = cost_diff(&map(&[("a", 100), ("b", 100), ("c", 100)]), &map(&[("a", 90), ("b", 110), ("c", 100)]));
        assert_eq!(rows.iter().filter(|r| r.is_regression()).count(), 1); // → exit 1
        // Pure improvement → 0 regressions (→ exit 0).
        let rows = cost_diff(&map(&[("a", 100)]), &map(&[("a", 50)]));
        assert_eq!(rows.iter().filter(|r| r.is_regression()).count(), 0);
        // No baseline at all (master / pre-task-1 base) → 0 comparable, 0 regressions.
        let rows = cost_diff(&map(&[]), &map(&[("a", 50), ("b", 99)]));
        assert!(rows.is_empty());
    }

    /// A sha-less `Links` (dry run): every URL helper returns `None`, so labels /
    /// cells render plain — keeps the label-substring assertions below unambiguous.
    fn no_links() -> Links {
        Links { repo: "o/r".into(), sha: None, tickets: TicketIndex::default() }
    }

    #[test]
    fn diff_markdown_marks_regressions_and_omits_unchanged() {
        let rows = cost_diff(&map(&[("a", 100), ("b", 100), ("c", 100)]), &map(&[("a", 80), ("b", 120), ("c", 100)]));
        let md = render_diff_markdown(&rows, &no_links());
        assert!(md.starts_with(DIFF_SENTINEL));
        assert!(md.contains("1 improvement(s), 1 regression(s)") && md.contains("build failing"));
        assert!(md.contains("| a |") && md.contains("🟢") && md.contains("-20.00%"));
        assert!(md.contains("| b |") && md.contains("🔴") && md.contains("+20.00%"));
        assert!(!md.contains("| c |")); // unchanged omitted from the widget
        // No-change case still upserts a benign comment (clears a prior regression).
        let clean = render_diff_markdown(&cost_diff(&map(&[("a", 100)]), &map(&[("a", 100)])), &no_links());
        assert!(clean.starts_with(DIFF_SENTINEL) && clean.contains("no cost change"));
    }

    #[test]
    fn the_gate_fails_only_past_the_tolerance_but_every_increase_is_a_regression() {
        // +5% and exactly +10% are regressions that pass; +10.001% fails; a zero base that
        // grows has no percentage and fails; an improvement never fails.
        let old = map(&[("a", 100_000), ("b", 100_000), ("c", 100_000), ("d", 0), ("e", 100_000)]);
        let new = map(&[("a", 105_000), ("b", 110_000), ("c", 110_001), ("d", 5), ("e", 90_000)]);
        let rows = cost_diff(&old, &new);
        let get = |l: &str| rows.iter().find(|r| r.label == l).unwrap();
        assert!(get("a").is_regression() && !get("a").fails_gate());
        assert!(get("b").is_regression() && !get("b").fails_gate());
        assert!(get("c").is_regression() && get("c").fails_gate());
        assert!(get("d").is_regression() && get("d").fails_gate());
        assert!(!get("e").is_regression() && !get("e").fails_gate());
        // The exit decision counts only the rows past the tolerance.
        assert_eq!(rows.iter().filter(|r| r.fails_gate()).count(), 2);
    }

    #[test]
    fn a_regression_within_the_gate_is_red_but_not_failing() {
        let rows = cost_diff(&map(&[("a", 1000)]), &map(&[("a", 1001)]));
        let md = render_diff_markdown(&rows, &no_links());
        assert!(md.contains("1 regression(s)") && md.contains("🔴"));
        assert!(!md.contains("build failing") && md.contains("within the 10% gate"));
        let html = render_diff_html(&rows, &no_links());
        assert!(html.contains("tr class=\"red\"") && html.contains("0 over the 10% gate"));
    }

    #[test]
    fn delta_pct_guards_zero_base() {
        let rows = cost_diff(&map(&[("a", 0)]), &map(&[("a", 5)]));
        assert_eq!(rows[0].delta_pct(), None); // undefined, shown as "—"
        assert!(rows[0].is_regression()); // classification still works (0 → 5)
        assert_eq!(fmt_delta(None), "—");
    }

    #[test]
    fn query_url_links_only_with_sha() {
        let links = Links {
            repo: "o/r".into(),
            sha: Some("abc123".into()),
            tickets: TicketIndex::default(),
        };
        assert_eq!(
            links.query_url("testdata/tpch-queries", "q6"),
            Some("https://github.com/o/r/blob/abc123/testdata/tpch-queries/q6.sql".to_string())
        );
        assert_eq!(
            links.query_url("testdata/tpcds-queries", "q14"),
            Some("https://github.com/o/r/blob/abc123/testdata/tpcds-queries/q14.sql".to_string())
        );
        // Synthetic micro-queries link the same way, via their hyphenated stem.
        assert_eq!(
            links.query_url("testdata/tpch-queries", "scan-limit"),
            Some("https://github.com/o/r/blob/abc123/testdata/tpch-queries/scan-limit.sql".to_string())
        );
        // no sha (dry run) → no link.
        assert_eq!(no_links().query_url("testdata/tpch-queries", "q1"), None);
    }

    fn one_row_dataset() -> Dataset {
        Dataset {
            label: "TPC-H",
            total: 1,
            canon_rel: "testdata/goldens/tpch.sf1",
            query_rel: "testdata/tpch-queries",
            rows: vec![test_row("q1", &[("gpu_tp4_sized", "enabled")], Some(100))],
            section_lines: SectionLines::new(),
        }
    }

    /// The registry read through its own loader, from a committed csv rather than from a
    /// `states` map built by hand.
    ///
    /// Every other widget test starts downstream of `load`, so all of them passed while
    /// `load` read only `MODE_COLUMNS` and every mode cell rendered `na` — a
    /// table of em-dashes, present and plausible and wrong. This is the only case that
    /// crosses the seam the defect was on.
    #[test]
    fn the_loader_reads_the_mode_columns() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../testdata/fixtures/two-row-registry.csv");
        let registry = Registry::load(&path);
        let rows: Vec<&RegistryRow> = registry.for_dataset("tpch").collect();
        assert_eq!(rows.len(), 2);
        let q6 = rows.iter().find(|r| r.query == "q6").expect("q6");
        assert_eq!(
            q6.states.get("tp1_single").map(String::as_str),
            Some("enabled"),
            "the loader did not read the plan columns"
        );
        assert_eq!(
            q6.states.get("cpu_tp1_single").map(String::as_str),
            Some("enabled")
        );
        assert_eq!(
            q6.states.get("gpu_tp1_single").map(String::as_str),
            Some("enabled")
        );
        let q1 = rows.iter().find(|r| r.query == "q1").expect("q1");
        assert_eq!(
            q1.states.get("cpu_tp1_single").map(String::as_str),
            Some("disabled"),
            "a disabled cell must not read as `na` either"
        );
    }

    /// And what that reaches: a cell built from a loaded row is not five em-dashes.
    #[test]
    fn a_loaded_row_renders_a_mode_cell_with_content() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../testdata/fixtures/two-row-registry.csv");
        let registry = Registry::load(&path);
        let dataset = build_dataset(
            "TPC-H",
            "testdata/goldens/tpch.sf1",
            "testdata/tpch-queries",
            std::path::Path::new("testdata/goldens/tpch.sf1"),
            &registry,
            "tpch",
        );
        let q6 = dataset.rows.iter().find(|r| r.query == "q6").expect("q6");
        assert_eq!(mode_cell_md(q6, ModeGroup::Plan), "✓✓———");
        assert_ne!(
            mode_cell_md(q6, ModeGroup::Cpu),
            "—————",
            "every mode read as `na`, which is what an unread column looks like"
        );
    }

    /// A registry row: enabled at two plan modes, one cpu, none on a device, with
    /// a cost the last enabled cpu mode carries.
    ///
    /// Its query is hyphenated on purpose. The registry spells one `scan_limit` and its golden
    /// section `== scan-limit`, so a cell looking its anchor up under the registry's spelling
    /// finds none and quietly links at the top of the file — which every `qNN` fixture passes.
    fn sample_row() -> Row {
        let mut r = test_row("scan_limit", &[], Some(100));
        for (column, state) in [
            ("tp1_single", "enabled"),
            ("tp1_rowgroup", "enabled"),
            ("cpu_tp1_single", "enabled"),
            ("gpu_tp1_single", "disabled"),
        ] {
            r.states.insert(column.to_string(), state.to_string());
        }
        r.peacockdb = Some(("tp1-single".to_string(), 140));
        r
    }

    fn sample_dataset() -> Dataset {
        Dataset {
            label: "TPC-H",
            total: 1,
            canon_rel: "testdata/goldens/tpch.sf1",
            query_rel: "testdata/tpch-queries",
            rows: vec![sample_row()],
            section_lines: SectionLines::from([(
                "tp1-single.plans".to_string(),
                BTreeMap::from([("scan-limit".to_string(), 42)]),
            )]),
        }
    }

    /// BOTH renderings carry the table, asserted per rendering rather than once. A table
    /// added to one and not the other is the failure to expect: the html is what a person
    /// looks at and the markdown is what the review actually reads, so neither standing in
    /// for the other is the point.
    /// The comment body has a 65,536-byte cap and the four tables were 127 KB, of which 60 KB
    /// was anchor markup. Both halves of the fix are asserted here: each part carries its own
    /// sentinel and only its own tables, and the only link left in either is the query cell's.
    /// The workflow's invocations and the binary's flags are one list, checked both ways.
    ///
    /// The forward direction is this hour's bug: `--md` was rejected by name while
    /// pipeline.yml's gate still passed it, so the binary panicked, `set +e` swallowed it and
    /// a dead flag read as a cost regression for an hour. The REVERSE is the one that would
    /// go unnoticed for longer — a flag nothing passes any more is a feature nobody runs, and
    /// nothing else would say so.
    #[test]
    fn every_workflow_flag_is_one_the_binary_accepts() {
        let wf = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/workflows/pipeline.yml"),
        )
        .expect("read pipeline.yml");
        // Invocations span continuation lines, so the whole run: block is one haystack per
        // call — a flag on a `\`-continued line belongs to the call above it.
        let mut passed: BTreeSet<String> = BTreeSet::new();
        let mut calls = 0;
        let mut in_call = false;
        for mut line in wf.lines() {
            if let Some(at) = line.find("cargo run").filter(|_| line.contains("-p cost-report")) {
                // A wrapper's flags before it, build-test.sh's `--pass-env`, are not ours.
                line = &line[at..];
                in_call = true;
                calls += 1;
            }
            if in_call {
                for word in line.split_whitespace() {
                    // `--` alone is cargo's separator, not a flag of ours.
                    if word.starts_with("--") && word.len() > 2 {
                        passed.insert(word.trim_end_matches('\\').to_string());
                    }
                }
                in_call = line.trim_end().ends_with('\\');
            }
        }
        assert!(calls >= 2, "found {calls} cost-report invocations in pipeline.yml");

        let known: BTreeSet<String> = FLAGS.iter().map(|f| f.to_string()).collect();
        let unknown: Vec<&String> = passed.difference(&known).collect();
        assert!(unknown.is_empty(), "pipeline.yml passes flags this binary refuses: {unknown:?}");
        // The reverse direction, against the DOC rather than the workflow: three flags are
        // local overrides with defaults (--testdata, --pages-url, --repo) and CI is right not
        // to pass them, so "the workflow passes every flag" would be false by design. What
        // must hold is that the documented surface and the accepted one are the same set —
        // that is where a dropped flag shows, and the doc still advertised `--md` and a
        // `--registry` that no longer exists when this test was written.
        let doc: BTreeSet<String> = include_str!("main.rs")
            .lines()
            .take_while(|l| !l.starts_with("use "))
            .flat_map(|l| l.split(|c: char| c.is_whitespace() || c == '[' || c == ']' || c == '|'))
            .filter(|w| w.starts_with("--") && w.len() > 2)
            .map(|w| w.to_string())
            .collect();
        assert_eq!(doc, known, "the usage doc and FLAGS name different sets");
    }

    /// The comment fits, measured over the registry this repo actually has.
    ///
    /// A fixture cannot fail this: the body grows by a row per query the rollout enables, and
    /// the four tables were 127 KB against the 65,536-byte cap before the legacy pair went.
    /// The run prints the margin as well as the verdict, since the number that matters is how
    /// many more queries fit. What is asserted is the thing GitHub checks — rendered bytes.
    #[test]
    fn the_pr_comment_fits_under_the_body_cap() {
        let (datasets, body) = the_real_comment();
        // The margin, not just the verdict: the body grows by a row per query enabled, so
        // the number a later reader needs is how many more fit — a guard that only says
        // "green" is one nobody can plan against.
        let margin = COMMENT_MAX_BYTES.saturating_sub(body.len());
        let tabled = datasets.iter().filter(|d| Markdown::Comment.tables(d));
        let per_row = body.len() / tabled.map(|d| d.rows.len()).sum::<usize>().max(1);
        println!(
            "{} bytes of {COMMENT_MAX_BYTES}, {margin} spare — about {} more queries at \
             {per_row} bytes a row",
            body.len(),
            margin / per_row.max(1)
        );
        assert!(
            body.len() <= COMMENT_MAX_BYTES,
            "the comment is {} bytes against the {COMMENT_MAX_BYTES}-byte cap — GitHub refuses \
             this with a 422 that reads as a permissions error",
            body.len()
        );
    }

    /// The real registry's datasets and the comment `the_pr_comment_fits_under_the_body_cap`
    /// measures, so the shape tests below read the body that is held to the cap.
    fn the_real_comment() -> (Vec<Dataset>, String) {
        let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata");
        let registry = Registry::load(&testdata.join("cost-registry.csv"));
        let links = Links {
            repo: "asymptote-tech/peacockdb".into(),
            sha: Some("0".repeat(40)),
            tickets: TicketIndex::default(),
        };
        let datasets = all_datasets(&testdata, &registry);
        let body = render_markdown(Markdown::Comment, &datasets, "https://p/", false, &links, None);
        (datasets, body)
    }

    /// No Features header, and no row wider than its header: a feature cell printed without its
    /// header leaves the word out and still shifts every row's Tickets cell one column right.
    #[test]
    fn the_comment_carries_no_features_column() {
        let (_, body) = the_real_comment();
        assert!(!body.contains("Features"), "{body}");
        let width = |cell: &str| -> usize {
            match cell.strip_prefix(" colspan=\"") {
                Some(rest) => rest[..rest.find('"').unwrap()].parse().unwrap(),
                None => 1,
            }
        };
        for table in body.split("<table>").skip(1) {
            let table = &table[..table.find("</table>").unwrap()];
            let mut rows = table.split("<tr>").skip(1);
            let header = rows.next().unwrap().matches("<th>").count();
            for row in rows {
                let cells: usize = row.split("<td").skip(1).map(width).sum();
                assert_eq!(cells, header, "a row with {cells} cells under {header} headers: {row}");
            }
        }
    }

    #[test]
    fn the_comment_collapses_pbench_to_its_summary_line() {
        let (datasets, body) = the_real_comment();
        let pbench = datasets.iter().find(|d| d.label == "pbench").expect("a pbench dataset");
        let line = format!("pbench** — {}/{} GPU-operational", pbench.operational(), pbench.total);
        assert!(body.contains(&line), "no `{line}` in:\n{body}");
        for stem in ["anti-null-preserved-condition", "bool-key-group"] {
            assert!(!body.contains(stem), "pbench's `{stem}` row is in the comment");
        }
        assert!(!body.contains("pbench-queries/"), "a pbench query link is in the comment");
        assert!(body.contains("tpch-queries/q1.sql\">q1</a>"), "TPC-H's q1 row went too");
    }

    #[test]
    fn the_page_keeps_features_and_every_pbench_row() {
        let (datasets, _) = the_real_comment();
        // A real ticket index: `ticket_link` exits the process on a ticket it cannot resolve.
        let links = Links {
            repo: "o/r".into(),
            sha: None,
            tickets: TicketIndex::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../llm-wiki")),
        };
        let html = render_html(&datasets, "https://p/", &links, None, None);
        assert!(html.contains("<th>Features</th>"), "the page lost its Features column");
        let pbench = datasets.iter().find(|d| d.label == "pbench").expect("a pbench dataset");
        for r in &pbench.rows {
            let cell = format!(">{}<", r.query);
            assert!(html.contains(&cell), "the page lost pbench's `{}` row", r.query);
        }
    }

    /// `ticket_widget.py` lays `testdata/report.html` out from the markdown `--widget-md` writes,
    /// so that rendering keeps what the comment drops.
    #[test]
    fn the_widget_tables_keep_features_and_every_pbench_row() {
        let (datasets, _) = the_real_comment();
        let links = Links { repo: "o/r".into(), sha: None, tickets: TicketIndex::default() };
        let md = render_markdown(Markdown::Whole, &datasets, "https://p/", false, &links, None);
        assert!(md.contains("<th><sub>Features</sub></th>"), "the widget lost its Features column");
        assert!(md.contains("<details><summary>pbench — "), "the widget lost pbench's table");
        let pbench = datasets.iter().find(|d| d.label == "pbench").expect("a pbench dataset");
        for r in &pbench.rows {
            assert!(md.contains(&format!(">{}<", r.query)), "no `{}` row", r.query);
        }
    }

    /// The checked-in `testdata/report.html` is the widget's page over the `--widget-md` tables.
    /// Laid out from the comment's markdown instead, it loses the Features column and every
    /// pbench row while each test above stays green.
    #[test]
    fn the_checked_in_report_keeps_features_and_every_pbench_row() {
        let (datasets, _) = the_real_comment();
        let report = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata/report.html");
        let page = std::fs::read_to_string(&report).unwrap();
        assert_eq!(
            page.matches("<sub>Features</sub></th>").count(),
            datasets.len(),
            "testdata/report.html wants one Features header per dataset; regenerate it with \
             `python3 scripts/ticket_widget.py`"
        );
        let pbench = datasets.iter().find(|d| d.label == "pbench").expect("a pbench dataset");
        for r in &pbench.rows {
            let row = format!("<tr id=\"pbench-{}\">", r.stem());
            assert!(page.contains(&row), "testdata/report.html has no `{row}`");
        }
    }

    /// The widget renders every corpus dataset, pbench included, and the three come from one
    /// constructor so `main` and the tests cannot disagree about which datasets exist.
    ///
    /// pbench has no `.duckdb_cost.txt` — `gen_duckdb_cost.sh` profiles tpch and tpcds only —
    /// so its rows render with no DuckDB cost. That is the state asserted here: a section that
    /// exists and carries rows, not one that happens to be empty.
    #[test]
    fn the_widget_renders_a_pbench_section_beside_the_benchmarks() {
        let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata");
        let registry = Registry::load(&testdata.join("cost-registry.csv"));
        let datasets = all_datasets(&testdata, &registry);
        let labels: Vec<&str> = datasets.iter().map(|d| d.label).collect();
        assert_eq!(labels, ["TPC-H", "TPC-DS", "pbench"]);
        let pbench = &datasets[2];
        assert!(!pbench.rows.is_empty(), "pbench has registry rows");
        // A real ticket index: `ticket_link` exits the process on a ticket it cannot resolve,
        // so this is also the claim that the tickets these rows carry are anchored in the wiki.
        // Most pbench rows name one; the three the device cycle left clean — `int8-key-group`,
        // `sparse-probe-left`, `sparse-probe-semi` — name none, and `tickets_html` renders `—`
        // for them without reaching `ticket_link` at all.
        let links = Links {
            repo: "o/r".into(),
            sha: None,
            tickets: TicketIndex::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../llm-wiki")),
        };
        let html = render_html(&datasets, "https://p/", &links, None, None);
        assert!(html.contains("pbench"), "the page names the section");
    }

    /// A registry cell quoted for its commas and quotes is one field, so the row is not ragged
    /// and the columns after it keep their places — the same split as peacockdb-core's
    /// `registry::split_csv_line`, `ticket_widget.py` and `duckdb_result.py`.
    #[test]
    fn a_registry_row_with_a_quoted_oracle_parses() {
        let modes: Vec<String> = MODES
            .iter()
            .flat_map(|mode| {
                [ModeGroup::Plan, ModeGroup::Cpu, ModeGroup::Gpu].map(|group| group.column(mode))
            })
            .collect();
        let states = vec!["enabled"; modes.len()].join(",");
        let q61 = "duckdb(no_sort, rel(1e-5, \"\"promotional_sales.promotions / all_sales.total \
                   * Int64(100)\"\"))";
        let text = format!(
            "dataset,sf,query,{},plan_status,features,tickets,stored,duckdb_oracle,cpu_oracle,\
             gpu_oracle,schema_validation\n\
             tpcds,1,q61,{states},ok,avg,288,result|result|fingerprint,\"{q61}\",\
             \"data_fusion(sort, exact)\",\"golden(no_sort, exact)\",enabled\n",
            modes.join(",")
        );
        let dir = std::env::temp_dir().join(format!("cost-report-csv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let path = dir.join("cost-registry.csv");
        std::fs::write(&path, text).expect("write the registry");
        let registry = Registry::load(&path);
        let _ = std::fs::remove_dir_all(&dir);
        let row = &registry.rows[0];
        assert_eq!((row.query.as_str(), row.tickets.as_slice()), ("q61", &["288".to_string()][..]));
        assert_eq!(row.states.get("cpu_tp4_sized").map(String::as_str), Some("enabled"));
        assert_eq!(
            split_csv_line("a,\"b, \"\"c\"\"\",d"),
            ["a", "b, \"c\"", "d"]
        );
    }

    /// A ticket a plan golden's refusal names exists. The reason a query does not plan is the
    /// content of these files, and a number that has been renumbered or never existed reads as
    /// an explanation while pointing at nothing. Here rather than in peacockdb-core, whose
    /// binaries are staged to hosts without the wiki: this crate is never staged.
    ///
    /// It does not require that a refusal name one: `not runnable` must, a `refused:` line
    /// need not, and carries its ticket on the registry row instead. The archive counts: a
    /// ticket keeps its number when it closes, and a refusal whose blocker was fixed elsewhere
    /// is a stale refusal to delete, not a broken reference.
    #[test]
    fn every_refusal_names_a_ticket_that_exists() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let testdata = root.join("testdata");
        let registry = Registry::load(&testdata.join("cost-registry.csv"));
        let tickets = TicketIndex::load(&root.join("llm-wiki"));
        for dataset in all_datasets(&testdata, &registry) {
            for mode in MODES {
                let path = root.join(dataset.canon_rel).join(format!("{mode}.plans.txt"));
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                // Both shapes of line that decline something: `refused` is the planner's,
                // and `not runnable` the crossing's. A ticket is cited in PARENTHESES, which
                // separates it from the `#5` in "at #5", a seq.
                let declines =
                    |line: &&str| line.starts_with("refused") || line.starts_with("not runnable");
                for line in text.lines().filter(declines) {
                    let cited: Vec<&str> = line
                        .match_indices("(#")
                        .filter_map(|(at, _)| {
                            line[at + 2..].split(|c: char| !c.is_ascii_digit()).next()
                        })
                        .filter(|number| !number.is_empty())
                        .collect();
                    assert!(
                        !cited.is_empty() || !line.starts_with("not runnable"),
                        "{}/{mode}: a plan the mode cannot cross names no ticket, so a reader \
                         has nowhere to go:\n{line}",
                        dataset.label
                    );
                    for number in cited {
                        assert!(
                            tickets.path_for(number).is_some(),
                            "{}/{mode}: a refusal names #{number}, which no ticket file \
                             anchors:\n{line}",
                            dataset.label
                        );
                    }
                }
            }
        }
    }

    /// A row whose five modes are all enabled reads at a glance: one heavier tick instead of
    /// five small ones. The widget is scanned for the rows that are NOT finished, and five
    /// identical glyphs is the shape that costs the most to scan past.
    #[test]
    fn a_cell_with_all_five_modes_enabled_shows_one_larger_tick() {
        let row = test_row(
            "q1",
            &MODES
                .iter()
                .map(|mode| (ModeGroup::Plan.column(mode), "enabled"))
                .collect::<Vec<_>>()
                .iter()
                .map(|(column, state)| (column.as_str(), *state))
                .collect::<Vec<_>>(),
            None,
        );
        assert_eq!(mode_cell_md(&row, ModeGroup::Plan), "✔");
        let html = mode_cell_html(&row, &no_links(), &sample_dataset(), ModeGroup::Plan);
        assert_eq!(html.matches('✓').count(), 1, "{html}");
        assert!(html.contains("class=\"all\""), "{html}");
    }

    /// And the other direction, which is what keeps the tick meaningful: one mode off and the
    /// cell is five glyphs again, so the heavier mark cannot stand for "nearly all".
    #[test]
    fn a_cell_with_any_mode_off_keeps_five_glyphs() {
        let mut columns: Vec<(String, &str)> = MODES
            .iter()
            .map(|mode| (ModeGroup::Plan.column(mode), "enabled"))
            .collect();
        columns[2].1 = "disabled";
        let pairs: Vec<(&str, &str)> = columns
            .iter()
            .map(|(column, state)| (column.as_str(), *state))
            .collect();
        let row = test_row("q1", &pairs, None);
        assert_eq!(mode_cell_md(&row, ModeGroup::Plan), "✓✓✗✓✓");
        let html = mode_cell_html(&row, &no_links(), &sample_dataset(), ModeGroup::Plan);
        assert_eq!(html.matches('✓').count(), 4, "{html}");
        assert!(!html.contains("class=\"all\""), "{html}");
    }

    /// Every dataset as the report builds them, from the committed registry and goldens.
    fn committed_datasets() -> Vec<Dataset> {
        let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata");
        let registry = Registry::load(&testdata.join("cost-registry.csv"));
        all_datasets(&testdata, &registry)
    }

    /// The registry spells a micro-query `scan_limit` and its `.cost.txt` section is
    /// `== scan-limit`, so a lookup under the registry's spelling prices no micro-query. Only a
    /// row with a cpu run enabled at some mode has a section to price.
    #[test]
    fn a_micro_query_is_priced_from_its_hyphenated_section() {
        let datasets = committed_datasets();
        let tpch = &datasets[0];
        let micro: Vec<&Row> = tpch
            .rows
            .iter()
            .filter(|r| r.n.is_none())
            .filter(|r| {
                MODES
                    .iter()
                    .any(|mode| r.state(&ModeGroup::Cpu.column(mode)) == "enabled")
            })
            .collect();
        assert!(
            !micro.is_empty(),
            "the registry holds no tpch micro-query a cpu run enables"
        );
        let unpriced: Vec<&str> = micro
            .iter()
            .filter(|r| r.peacockdb.is_none())
            .map(|r| r.query.as_str())
            .collect();
        assert!(
            unpriced.is_empty(),
            "micro-queries with no PeacockDB cost: {unpriced:?}"
        );
    }

    /// `gen_duckdb_cost.sh` profiles every tpch and tpcds query file, so each of their registry
    /// rows has DuckDB's cost; pbench has none, as the widget's pbench test says.
    #[test]
    fn every_registry_query_has_a_duckdb_cost() {
        let missing: Vec<String> = committed_datasets()
            .iter()
            .filter(|d| d.label != "pbench")
            .flat_map(|d| {
                d.rows
                    .iter()
                    .filter(|r| r.duckdb.is_none())
                    .map(|r| format!("{}/{}", d.label, r.query))
            })
            .collect();
        assert!(missing.is_empty(), "no `.duckdb_cost.txt` for: {missing:?}");
    }

    #[test]
    fn the_comment_carries_the_table_and_only_the_query_link() {
        let linked = Links {
            repo: "o/r".into(),
            sha: Some("deadbeef".into()),
            tickets: {
                let mut tickets = TicketIndex::default();
                tickets.add("llm-wiki/tickets.md", ["163".to_string()]);
                tickets
            },
        };
        let mut d = sample_dataset();
        d.rows[0].tickets = vec!["163".to_string()];
        let text = render_markdown(Markdown::Comment, std::slice::from_ref(&d), "https://p/", false, &linked, None);

        assert!(text.starts_with(SENTINEL), "{text}");
        assert!(text.contains("GPU-operational</summary>"), "the comment lost its table");

        // Every anchor is the query cell's. A ticket, cost or mode-cell link returning is
        // what would put the comment over the cap.
        for anchor in text.match_indices("<a href=\"") {
            let tail = &text[anchor.0..];
            assert!(
                tail.contains("tpch-queries/"),
                "an anchor that is not the query cell's: {}",
                &tail[..tail.len().min(90)]
            );
        }
        assert!(text.contains("#163"), "ticket numbers must survive as text");
        assert!(!text.contains("tickets.md#t163"), "a ticket link came back");
    }

    #[test]
    fn both_renderings_carry_the_mode_table() {
        let html = render_html(&[sample_dataset()], "https://p/", &no_links(), None, None);
        assert!(html.contains("TPC-H"), "{html}");
        let md = render_markdown(Markdown::Comment, &[sample_dataset()], "https://p/", false, &no_links(), None);
        assert!(md.contains("GPU-operational"), "{md}");
        // Four leading spaces is a code block, whatever produced them — and what produced
        // them here was a `\` continuation after a `\n\n`, which carries the source's own
        // indentation into the output. `contains` cannot see it: an indented header still
        // contains its text. Asserted by the class rather than by the line, so a reflow of
        // any string in this function is caught rather than this one instance.
        assert!(
            !md.lines().any(|line| line.starts_with("    ")),
            "a markdown line is indented four spaces, which GitHub renders as a code block \
             rather than as what it is:\n{md}"
        );
        // Five glyphs per cell, one per mode, and the modes named where a hover cannot.
        assert!(md.contains(&MODES.join(", ")), "{md}");
        for rendering in [&html, &md] {
            assert!(
                rendering.contains("140"),
                "the cost of the last enabled cpu mode is missing: {rendering}"
            );
        }
    }

    /// An enabled glyph lands on its query's SECTION, not on the top of a file holding
    /// twenty of them — which after the rollout is ninety-nine, and is not the distinction
    /// the cell exists to draw. A blob view cannot address a section by name; it can address
    /// a line, and the line is read once per file rather than per cell.
    #[test]
    fn an_enabled_glyph_links_at_its_own_section() {
        let linked = Links {
            repo: "o/r".into(),
            sha: Some("deadbeef".into()),
            tickets: TicketIndex::default(),
        };
        let d = sample_dataset();
        let cell = mode_cell_html(&d.rows[0], &linked, &d, ModeGroup::Plan);
        assert!(
            cell.contains("tp1-single.plans.txt#L42"),
            "the glyph does not land on the section: {cell}"
        );
        // The mode with no line recorded still links, at the file: a missing anchor is worse
        // as a missing link.
        assert!(
            cell.contains("tp1-rowgroup.plans.txt\" title="),
            "a mode with no recorded line lost its link entirely: {cell}"
        );
    }

    /// The lines come from the committed goldens, so the map is read rather than assumed.
    #[test]
    fn the_section_lines_are_read_from_the_goldens() {
        let canon = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../testdata/goldens/tpch.sf1");
        let lines = section_lines(&canon);
        let cpu = lines
            .get("tp1-single-mini.cpu")
            .expect("the mode's execution golden");
        let at = *cpu.get("q6").expect("q6 has a section");
        let text = std::fs::read_to_string(canon.join("tp1-single-mini.cpu.txt")).unwrap();
        assert_eq!(
            text.lines().nth(at - 1),
            Some("== q6"),
            "the line the anchor names is not the section header"
        );
    }

    /// The three cells report three different things about one query, so a row enabled for
    /// planning and not for a device must not render alike in all three.
    #[test]
    fn the_three_mode_cells_report_three_different_things() {
        let r = sample_row();
        assert_eq!(
            mode_cell_md(&r, ModeGroup::Plan),
            "✓✓———",
            "two of five planned"
        );
        assert_eq!(mode_cell_md(&r, ModeGroup::Cpu), "✓————", "one of five runs");
        assert_eq!(
            mode_cell_md(&r, ModeGroup::Gpu),
            "✗————",
            "one off against a ticket"
        );
    }

    #[test]
    fn query_cell_linked_with_sha_plain_without() {
        let linked = Links { repo: "o/r".into(), sha: Some("deadbeef".into()) , tickets: TicketIndex::default() };
        let url = "https://github.com/o/r/blob/deadbeef/testdata/tpch-queries/q1.sql";
        // The comment abbreviates the commit and the page does not, which is the one place the
        // two renderings differ by design: the comment has a 65,536-byte cap and 33 bytes a row
        // is 7 KB over the whole corpus, while the page is archived per sha and addressable by
        // it. Both URLs resolve on GitHub.
        let short = "https://github.com/o/r/blob/deadbee/testdata/tpch-queries/q1.sql";

        let html = render_html(&[one_row_dataset()], "https://p/", &linked, None, None);
        assert!(html.contains(&format!("<a href=\"{url}\">q1</a>")));
        let md = render_markdown(Markdown::Comment, &[one_row_dataset()], "https://p/", false, &linked, None);
        assert!(md.contains(&format!("<a href=\"{short}\">q1</a>")), "{md}");
        assert!(!md.contains(url), "the comment kept the full sha: {md}");

        // No sha → plain q1 cell, no query link.
        let html_plain = render_html(&[one_row_dataset()], "https://p/", &no_links(), None, None);
        assert!(html_plain.contains("<td>q1</td>") && !html_plain.contains("q1.sql"));
        let md_plain = render_markdown(Markdown::Comment, &[one_row_dataset()], "https://p/", false, &no_links(), None);
        assert!(md_plain.contains("<td>q1</td>") && !md_plain.contains("q1.sql"));
    }

    #[test]
    fn diff_query_url_parses_dataset_and_qn() {
        let links = Links { repo: "o/r".into(), sha: Some("cafe".into()) , tickets: TicketIndex::default() };
        assert_eq!(
            diff_query_url(&links, "tpch.sf1/q1"),
            Some("https://github.com/o/r/blob/cafe/testdata/tpch-queries/q1.sql".to_string())
        );
        assert_eq!(
            diff_query_url(&links, "tpcds.sf1/q14"),
            Some("https://github.com/o/r/blob/cafe/testdata/tpcds-queries/q14.sql".to_string())
        );
        // Synthetic (non-qN) golden → no link.
        assert_eq!(diff_query_url(&links, "tpch.sf1/scan_limit"), None);
        // No sha → no link even for a well-formed label.
        assert_eq!(diff_query_url(&no_links(), "tpch.sf1/q1"), None);
    }

    #[test]
    fn diff_widget_links_labels_when_sha_present() {
        let links = Links { repo: "o/r".into(), sha: Some("cafe".into()) , tickets: TicketIndex::default() };
        let rows = cost_diff(&map(&[("tpch.sf1/q1", 100)]), &map(&[("tpch.sf1/q1", 120)]));
        let url = "https://github.com/o/r/blob/cafe/testdata/tpch-queries/q1.sql";

        let md = render_diff_markdown(&rows, &links);
        assert!(md.contains(&format!("[tpch.sf1/q1]({url})")));
        let html = render_diff_html(&rows, &links);
        assert!(html.contains(&format!("<a href=\"{url}\">tpch.sf1/q1</a>")));

        // No sha → plain label, no link.
        let md_plain = render_diff_markdown(&rows, &no_links());
        assert!(md_plain.contains("| tpch.sf1/q1 |") && !md_plain.contains("q1.sql"));
    }

    #[test]
    fn render_history_lists_newest_first_with_links() {
        let m = vec![
            ("abc1234def".to_string(), "2026-06-23 12:00".to_string()),
            ("0009999aaa".to_string(), "2026-06-20 10:00".to_string()),
        ];
        let html = render_history(&m);
        assert!(html.contains("href=\"abc1234def/index.html\""));
        assert!(html.contains("<code>abc1234</code>")); // shortened
        assert!(html.contains("(latest)")); // first entry flagged
        // newest entry appears before the older one.
        assert!(html.find("abc1234def").unwrap() < html.find("0009999aaa").unwrap());
    }
}
