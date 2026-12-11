# peacockdb coding style

- **Create useful abstractions.** New code should introduce (or reuse) abstractions that
  make later reuse easy — a shared driver, a trait, a helper — rather than copies of
  similar logic.
- **Small files:** under 1000 lines. Split by responsibility (`plan/`, one file per node
  family, and `executor/cpu_backend/` are the pattern). A component's `mod.rs` is exempt: it
  is a facade of declarations, and the limit it wants is set once the layout has settled.
- **Interfaces/traits in separate files** from their implementations
  (`executor/mod.rs` declares the seven category traits and `Backend`; the batch types are
  implemented in `executor/{cpu_batch,gpu_batch}.rs`).
- **Short functions:** under 150 lines in most cases.
- **Comments say *why*, briefly.** Only non-obvious constraints, invariants, and gotchas —
  never what the next line does, never process history. If a comment documents an
  important historical decision, a distilled version may go to
  `llm-wiki/archive/historical-comments.md` instead of living in the code.
- **Comment length is capped.** Four lines for a comment inside a function body, ten for
  one above a declaration or at the top of a file. A comment past its cap has stopped
  annotating and started explaining, and an explanation nobody can find unless they are
  already reading this function is one nobody reads — move it to `llm-wiki/` and leave
  the line that points there.
- **Match surrounding idiom** (naming, comment density, error handling). Trust rustfmt;
  don't hand-format — and run it over the files you touched, never the crate, which
  predates the installed rustfmt and reformats 49 of them. A `mod.rs` is not one file for
  this purpose: rustfmt follows `mod` declarations, so formatting one reformats every file
  below it. Name the leaves instead.
- **C++ formatting** is defined by `.clang-format` at the repo root. Apply it to the
  lines you changed — `git clang-format` — never to whole files: the tree was never
  machine-formatted, so reformatting one file to fix one function buries a three-line
  change in three hundred.
- **Python:** plain module filenames — no leading underscores.
- **Bash: the flag set is an interface, and failure is fatal.** No flag that another
  flag already implies, and none whose only effect is the default. Contradictory
  combinations are rejected with a message naming the contradiction — never resolved by
  argument order, which makes the same two flags mean different things depending on how
  they were typed. Validate every argument, and that the run will actually do something,
  *before* the first side effect: a typo should fail before it ships files, not halfway
  through. Prefer `set -euo pipefail`, and remember what it does not cover: an `exit`
  inside `$(…)` ends the subshell only; an empty list makes a `for` body vanish
  silently, so a derived-but-empty work set must be an explicit error rather than a
  green no-op; and a failing `&&` list is ignored at statement level but becomes the
  return value when it is a function's *last* command, so `[ -f x ] && do_thing` written
  at the end of a function silently fails the caller. Where execution genuinely must continue past a failure (running every
  test binary before reporting), say why at the site and accumulate the status so the
  script still exits non-zero.
- **No defensive code for impossible scenarios**; trust internal invariants and framework
  guarantees. No fallbacks or feature flags the task didn't ask for.
- **Test code is never in a production file.** A module's unit tests are a child module in a
  file of their own — `validate.rs` beside `validate/tests.rs` — never an inline
  `#[cfg(test)] mod tests { … }`. Every test-only path in `src/` carries `test` in its name
  (`src/tests/`, `plan/tests/`, `driver/tests/mock.rs`), so a reader tells test code from
  production code by the path alone. A `#[cfg(test)]` sits on a test-module declaration and
  nowhere else, bar the register below. `test_source_formatting` (cost-report) checks all three.
- **A test module declares the lowest build rung it needs, and its name says which.** The three
  shapes nest — `rust-only` ⊂ default ⊂ `gpu` — and a module says what it needs, never what it
  excludes: `#[cfg(test)] mod tests;` for pure Rust, `#[cfg(all(test, not(feature = "rust-only")))]
  mod ffi_tests;` for the FFI linked, `#[cfg(all(test, feature = "gpu"))] mod gpu_tests;` for a
  device. Above the floor the name and the gate imply each other, in both directions, and the
  layout test holds them to it: that is what lets one CI line select one rung by path filter,
  `-- ffi_tests::` or `-- gpu_tests::`, without re-running the rungs beneath it. The two ends of
  the ladder are exclusive by `compile_error!`.
- **`#[cfg(test)]` marks test code, and test code is what exists to serve tests** — whether or
  not it contains an assertion. A one-line wrapper that hands a test an object it could not
  otherwise reach is test code; being compiled only in a test build is exactly right for it,
  since a test build is the only build that can matter to it.
- **A `#[cfg(test)]` item outside a test module is allowed in one case: a cross-component
  entry point.** The item reaches something private to its own module, and its callers are
  tests in another component — or the next hop of such a chain, since a subcomponent's item is
  reached through its parent's `mod.rs`, which then carries a gated delegate of its own
  (`has_finish_pass` is two rows: `cpu_backend/mod.rs`, then `executor/mod.rs`). Neither side
  can host it — the callers cannot see the private item, and the owning module's `tests` child
  is invisible to the other component — so it is declared in the owning module's `mod.rs`, like
  any other item that crosses a boundary. Every such item is registered in `TEST_ONLY_ITEMS`
  (cost-report's `test_source_formatting/test_code.rs`) with its file and callers; the layout test checks the
  item exists, the callers exist, and the doc comment names them, in both directions, and
  allows a `#[cfg(test)] use` only in a file that holds an entry. The register is the decision
  to grow the set — an unregistered gate fails the test. Not a case: a helper that only reads a
  private field of its own module. The field is visible to that file's child `tests` module, so
  the helper goes there as an inherent `impl` with `pub(crate)` methods, which any test module
  can call (`driver/partitioned/tests.rs`, `cpu_backend/join/tests.rs`).
- **What `#[cfg(test)]` is not is a way to quiet `dead_code` on production code.** An item behind
  it is absent from a release build, so it is never type-checked against a change made for
  shipping code. A production item that nothing ships yet stays `pub(crate)` and keeps its
  warning, which is the honest signal — answer that with a caller, with deletion, or with
  `#[allow(dead_code)]` and the reason at the site.
- **A bug the review finds ships with a regression test**, red before the fix — a defect proved
  only by the reader who found it is one the next refactor is free to restore.
- **No scope-creep refactors**: a bug fix doesn't need surrounding cleanup.

## Names

Kernighan's rules, written down after the fact rather than followed from the start.

- **Length is proportional to scope** (K&R §2.1). A loop index is `i`; a name crossing a
  module, a trait or the FFI earns words. Both halves bite: a paragraph-long name in a
  three-line body is noise, and a terse one in an exported signature is a puzzle.
- **A name says what a thing is, never how it came to be.** No `new` in the sense of the
  newer one — `ExecutorNew`, `process_v2` — no `additive`, no ticket number, no task id.
  Rust's `Type::new` is a constructor, not a version marker. The manner of a change is the
  shortest-lived fact about it, git holds it already, and the reader who greps a year later
  is looking for behaviour. The case: T9's gtest suite shipped as `AdditiveAbi` — a suite
  about per-call scan reads and row ranges, named after the fact that it was added without
  breaking anything.
- **Functions get active names, and an inaccurate name is worse than a vague one**
  (Kernighan and Pike, *The Practice of Programming*). A `check_` that also repairs has
  misled every reader who trusted it.
- **A function returning `bool` is named as a claim, not an action.** It answers a question, so
  the call site should read as something that is true or false: `is_`, `has_`, `can_` and
  `needs_` are the usual forms, and `probe_reads_build`, `rows_are_certain` and `satisfied_by`
  are equally good without a prefix. `makes_a_finish_pass` is not — "makes" promises the call
  does something, and a caller who believes it looks for the effect. It becomes
  `has_finish_pass`. A function that genuinely acts *and* reports is not a predicate and keeps
  its active name; the bool is its result, not its subject.
- **The same thing carries the same name everywhere, and one name means one thing** —
  across the FFI most of all, where two names for one value is how the two sides drift
  without either being wrong. The inverse costs as much: `ScanBatch` in the flat buffers
  means partitions while `CudfCoalesceBatches.target_batch_size` in the same buffers means
  Arrow batches, which architecture.md has to carry a naming trap for.

## Length limits

- **A ticket is at most 15 lines**: one header, at most two stating the problem, the rest
  describing it. What runs longer is a design document wearing a ticket's number — put it
  in `llm-wiki/tasks/` and let the ticket point at it. The cap is also what keeps the list
  usable: a reader triaging 75 tickets reads headers and first lines, so a ticket that
  buries its problem statement on line 20 is not being read at all. One exception: a ticket
  carrying a deferred fix, at the detail that stops the next reader re-deriving it, may run to
  thirty. A fix worked out and then thrown away costs more than the lines do.
- **A ticket is about code, never about documentation.** A stale sentence, a dead link, a
  count that no longer adds up, a widget rendering any of them — fix it in the commit that
  found it. Documentation is anything whose product is prose for a reader: `llm-wiki/`, code
  comments, and the rendered cost report. Filing costs a number, a triage pass and a reader's
  attention, and the page stays wrong for as long as it sits in the list. A ticket asking that
  a page say more is the same shape — pages grow when a human asks, not when a ticket does.
- **Architecture pages describe the current state, not the route to it.** No "was X, now
  Y", no account of what an earlier attempt did or why it was abandoned. `architecture.md`
  and `build-test.md` answer what is true today; git holds the sequence, and a decision
  worth carrying forward goes to `llm-wiki/archive/`. A page that narrates its own history
  makes the reader work out which sentence is still in force.
- **A commit message, a PR description or a PR comment is at most 10 lines**, subject line
  included. All three are read in a narrow column next to the thing they describe, and the
  diff is the detail — a message that restates the diff is read by nobody, and one that
  argues a design is in the wrong place. Point at the ticket or the task spec instead, which
  is where a later reader will look anyway.

## Visibility
Four boundaries, each one thing. **The crate** exposes what the CLI calls: 49 bare `pub` items in
six files, listed by file and name — fields included — in `SURFACE` (cost-report's
`test_source_formatting/visibility.rs`). **A component** — `plan`, `planner`, `optimizer`,
`executor`, `wire`, `plan_text`, `stats` — is a directory whose `mod.rs` declares its whole API
`pub(crate)`, reachable by sibling components and by nothing outside the crate; `common.rs` is a
file rather than a directory, what the components share, declared in one place. **A subcomponent** —
`executor/cpu_backend`, `executor/driver`, `planner/translator` and the rest — is declared `mod`,
reachable only from inside its parent, its API its own `mod.rs`. **`test_support`** is a
component-shaped child of the crate root whose API is bare `pub` behind a feature, with signatures
free of engine types. **`prototypes`** sits behind the same feature under the same rules, and may
name the harness's types.

- **The crate's API is the CLI's.** Bare `pub` in `src/` means "the binary calls this", and
  everything a component exposes to its siblings is `pub(crate)`. The surface is `run`,
  `CpuBackend`, `plan`, `PlanKnobs`, `BatchSizing`, `SMALL_TABLE_BYTES`, `build_session_state`,
  `register_tables_for` and `stats`' `analyze` with its `Method`, plus what their signatures close
  over — a `pub` trait makes its associated-type bounds and its methods' types as public as itself,
  an enum variant's fields are always public, and the `impl Backend for CpuBackend` makes the eight
  `Cpu*` executor types a hard error at anything less — so `run<B: Backend>` closes over 30 of the
  49 and `plan` over eight, `GpuNode`'s supertrait `IntoAnyBox` among them, beside the eleven the
  CLI names. A new row in `SURFACE` needs the receipt: `cargo build -p peacockdb` failing without
  it, or `private_interfaces` (or `private_bounds`) on a row already listed.
- **`SURFACE` is the gate; `#![warn(unreachable_pub)]` is the signal.** A `pub` item written
  anywhere in `src/` outside `test_support`, `prototypes/mod.rs` and the table fails
  `bare_pub_is_the_surface_and_nothing_else` in the layout test, which CI runs; a `pub` field
  on a `pub(crate)` struct is outside both the guard and the lint, and stays by convention. The lint says so first, at the compile the developer is already
  watching — but it is `warn`, and nothing in CI counts warnings, so it fails nothing on its
  own. Inside a private module `pub` and `pub(crate)` are identical to rustc — the module's
  privacy is the wall — so the distinction is for the reader, for the blast radius when a
  module is ever opened, and for `private_interfaces`, which passes silently over a `pub` type
  nothing can name and fires on the `pub(crate)` one.
- **`pub mod` appears in `lib.rs` and nowhere else**: eight components unconditionally, and
  `test_support` and `prototypes` behind `test-support`, the second under the first's rules.
  `pub_mod_declares_a_component_and_nothing_else` pins both lists. No exemption, no register; a
  `pub mod` below `lib.rs` is a violation with no sanctioned form.
- **A subcomponent is declared `mod`, not `pub mod`** — `mod scan_mapping;`, never
  `pub mod scan_mapping;`, which would make `planner::translator::scan_mapping::Mapping`
  nameable crate-wide and leave the wall on paper. What a sibling component needs is declared in
  the component's own `mod.rs`. Implementation modules are declared `mod x;` with `pub(crate)`
  items: the module's own privacy is the boundary, so a path through it is refused whatever the
  item says and `pub(super)` is never needed.
- **No `pub` in `test_support` names a type from another component.** The harness is what the
  corpus binaries reach the engine through, and it is a facade only while no parameter, return
  or `pub` field there names a component's type — std, arrow and the harness's own types are
  what remain: `pub fn tree() -> Box<dyn GpuNode>` puts `GpuNode` on the surface under another
  name, and it compiles. The engine type stays behind a `pub(crate)` body. The components are
  whatever `lib.rs` declares, and `no_test_support_signature_names_a_component_type` scans
  `test_support/mod.rs`, the one file `a_components_api_is_declared_in_its_mod_rs` lets a `pub`
  appear in. It scans `prototypes/mod.rs` the same way, where the harness counts as the
  prototypes' own.
- **Nesting may go three deep** where the innermost earns it — `planner/translator/scan_mapping/`
  is 720 lines behind three entry points — under the same `mod` rule at each level. A directory
  with a one-item facade and a hundred lines behind it is an implementation module wearing one.
- A re-export is not allowed, at any visibility: a restriction changes who can name the item,
  not where it is declared. Inline the declaration into `mod.rs`, or into `common.rs` for what the
  implementation modules share; where a sibling has to reach one, `mod.rs` carries a
  `pub(crate) fn` whose body delegates. A child reaches into its parent; a parent never
  re-exports a child. A body in `mod.rs` is one expression, and a struct keeps its production
  inherent `impl` there; a test-only inherent `impl` is the carve-out above, in a `tests` module.
- An implementation module may implement any trait for a type its component declares and define
  free functions the `mod.rs` delegates to. It may not declare the component's API.
- Absolute `crate::` paths across a component boundary, `super::` only within one. `mod.rs` and
  `common.rs` have no length limit; every other file keeps the 1000-line one.
- **What the compiler enforces**: a component is reachable only through its `mod.rs`, and a
  subcomponent only from inside its parent, both by module privacy. **What
  `test_source_formatting` must**: sibling reach between subcomponents of one component, where a
  `pub` appears at all and that it is in `SURFACE`, that `pub mod` sits in `lib.rs` alone and
  `pub(crate) mod` only in a test directory, and a type
  from a private module in a public signature — `private_interfaces` reads nominal visibility,
  so an unreachable type spelled `pub` passes it silently.
- **Two components and a subcomponent have no production caller.** The CLI runs
  `run::<CpuBackend>` and prints results, so `wire`, `plan_text` and `executor/gpu_backend` are
  reached only by the device test rung, the corpus harness and the goldens; each says so with a
  `cfg_attr` on its `mod.rs` or its declaration that allows `dead_code` where those callers are
  absent, and the attribute leaves with the first production caller. `stats`' catalog and footer
  cache are the same case item by item: the CLI calls only `analyze`, and until a planner rule
  reads them their callers are the opt cells and the tests, so each carries
  `cfg_attr(not(test), allow(dead_code))`; `planner::PlanStatistics`, which carries them to the
  rules, has a plain `allow(dead_code)` with its reason.
- **Why the backend types were not hoisted into `executor/mod.rs`.** Task 2 of the layout chain
  could not put them behind a `mod` wall while `test_gpu_executors` was a separate crate, and
  listed three answers to how a separate crate reaches them. Task 4 answered it a fourth way by
  ending the separation. Measured then, exactly one reach into the backend children came from
  outside their directory — `wire/tests.rs`'s `CpuJoin`, replaced by the `has_finish_pass`
  delegation — and `executor/driver` names none of them, going through `Backend`. Types hoisted
  into `executor/mod.rs` would land as `pub(crate)` and be no more reachable than they are in
  `accumulate.rs`, so the hoist has no consumer and no ticket: a rearrangement nothing calls for
  is the cosmetic case.

## Antipatterns

Most of these shipped here and cost something, and are recorded with the case that
revealed them, because the general rule is easy to nod along to and hard to recognize in
your own diff. An entry with no case attached is stated generically on purpose; add the
case when one turns up.

### Building around a bug

You find a bug while doing something else, and fixing it is not in this task. You may not
design around it. A branch, a filter, a flag or an enum variant that exists only to avoid the
broken path bakes the bug into the shape of the code, and the shape outlives the fix: the fix
lands, the scaffolding stays, and no later reader can tell it from a requirement.

Three steps instead.

- **Attribute it to a ticket** — an existing one if it is the same bug, a new one otherwise.
- **Write a test named `bug_<what it does wrong>`**, asserting the wrong behaviour, with the
  ticket number in a comment above it. It passes today. It is the record that the behaviour is
  known and unfixed, and it goes red the moment someone fixes the bug — which is the signal to
  delete it, in that same change. The Names rule against ticket numbers still holds: the prefix
  says what the test is, and the number lives in the comment.
- **Leave the production code alone.** No special case whose only reason is the bug.

Every other test in the tree asserts what is right. A `bug_` test is the one place that asserts
what is wrong, so the prefix is what stops a reader taking a scar for a requirement — and it
makes "which known-wrong behaviours does the engine still have" a grep instead of a memory.

The case, on the casts branch: `exports.rs` predicted three ways the device's exported type can
differ from the declared one and carried the reason as an enum — one inherent to cuDF, one a bug
with a fix due in the next task (#187), one assumed unreachable. The cast at the unload then
filtered on the reason name, so the bug had a variant of its own and that variant steered the
dispatch. The third case fell out of the whitelist with nothing failing. Under this rule the bug
is a `bug_` test and not a variant, and the cast is decided by whether the divergence is
inherent.

### Encapsulation violations

Reaching past an interface into what it was meant to hide — reading or writing private
state, depending on a representation its owner is free to change, re-implementing a rule
that lives inside the boundary, or letting a caller assemble something only the owner
should assemble.

It compiles and it passes, which is why it survives review. The cost comes later: the
owner can no longer reason about its own invariants, because correctness now depends on
code it cannot see, and a change that is local by every reasonable reading breaks
something far away. The rule gets duplicated rather than moved, so the two copies drift
and the one that is wrong is whichever the reader did not open.

Fix the interface rather than the caller: add the operation the caller actually needs, and
keep each invariant on the side of the boundary that owns it.

### A large behavior change triggered implicitly by the arguments

A function that switches to fundamentally different behavior based on some combination of
its inputs — a magic value, a string it parses, a pair of flags read together — hides the
most important thing it does. The caller reads one call and cannot tell which behavior it
gets. Worse, the switch has no natural place to fail: feed it an input nobody anticipated
and it picks a branch silently, with no diff to the switching code and nothing going red.

Make the behavior an explicit parameter with a name — an enum, not a bool and not a string
— so the call site states which one it wants. Where an input genuinely must be decoded
back into behavior (a frozen file format, an external contract, anywhere there is no call
site to state it at), keep the mapping **exhaustive**: an unlisted value panics naming its
fix rather than falling through to a default nobody chose.

The case that revealed it, in the test harness: `partition_mode("tp8-standard")` returned
`RealMultiPartition` and every other device label fell through to `SinglePartition`, so
which executor a test ran was a side effect of how its golden file happened to be named.
Adding a device — a memory-constrained genuine-8-way tier (#91) — would have routed it to
the wrong executor with nothing failing. The mode is now a parameter stated at the call
site. One lookup survives, `mode_named` in `src/test_support/mod.rs`, which resolves the
mode ident a `corpus_query!` line writes: it is exhaustive, so an unknown one panics naming
the five rather than planning some default nobody chose.

The same shape appears as a bool that means two unrelated things, a trailing `Option`
whose `None` selects a different algorithm, and an argument order that is not type-checked
because both parameters are the same type.

### A doc comment reassigned by an insertion

A doc block belongs to the declaration below it, so one inserted above takes it and leaves the
original none — nothing reads as missing, which is why review passes it. A split leaves the block
behind a blank line and a guard decides that; an insertion is contiguous and shows only in a diff,
so read each block's first sentence. The ticket files' `<a id>` anchors the same way: #177 took #170's.

### A thread-local as an output or side-channel argument

Found during the executors refactor: `execute_one`/`execute_node` passed node inputs
through an anonymous-namespace `thread_local`, which is per-translation-unit — splitting
the file would have silently forked the variable and re-executed whole subtrees (correct
answers, exponential cost, invisible to correctness tests). Pass inputs and outputs
explicitly through parameters; never smuggle them through thread-locals or globals.

### A test that reads the checkout

A test does not read the checkout at run time beyond testdata: not `src/`, `tests/`, `cpp/`,
`scripts/`, `.github/` or `llm-wiki/`. A staged binary runs where the checkout is not, and a
test whose input is source text is a test of the text. A line list the test needs is compiled in
(`include!`), not read. cost-report is never staged, so its tests may read the ticket files, and
its `test_source_formatting` may read source, whose subject is the source tree.
`no_core_test_reads_the_checkout` holds peacockdb-core to it.

The case: `ticket_is_open` read `llm-wiki/tickets/`, and two benchmark checks parsed
`corpus_cases.inc`, all through `CARGO_MANIFEST_DIR`. They passed locally and failed on verda,
which is shipped binaries and testdata only (#252).

### A reader that stops at the first match

Code that searches text for a marker — a section header, a delimiter, an attribute in a golden
file — and takes the first hit, in a file where a second hit is possible. It is correct for
every input anyone has written so far, which is why it passes review and keeps passing.

Four instances turned up in one branch: a reader that took the first section of a report, one
that took the first segment of a diff line, one that took the first invocation in a script, and
a golden header that was cut short at the first occurrence of an attribute. Each was green
until a second thing appeared beside the first.

Read every match, or write the one line that says why the first is the right one. "There is
only ever one today" is a sentence that stops being true with nobody touching the reader.
