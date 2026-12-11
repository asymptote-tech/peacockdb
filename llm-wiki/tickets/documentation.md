# Documentation and agent tooling

## Contents

- [#324 (pages to the doc rules) four wiki pages do not follow the documentation rules](#t324)
- [#325 (graphify for agents) agents read the code by grep, and the code graph is stale and reachable only by hand](#t325)

<a id="t324"></a>
### #324 (pages to the doc rules) four wiki pages do not follow the documentation rules
The rules are in `coding-style.md`, section Documentation. `architecture.md`, `build-test.md`,
`coding-style.md` and `prompts.md` break them in many places.
A script counted sentences over 25 words on 2026-12-11. It split text at sentence ends and
skipped code blocks, indented blocks and tables, so the counts are approximate:
- `architecture.md`: 300 of 704 sentences; the longest has 158 words.
- `build-test.md`: 521 of 1604; the longest has 359 words.
- `coding-style.md`: 79 of 233; outside its Documentation section, the longest has 166 words.
- `prompts.md`: 94 of 239; the longest has 151 words. It also tells dated history.
Nobody checked the other rules, such as terms defined before use. Move one page per task, a
section at a time. Done when each page meets every rule in Pages and task specs, and every
pointer to this ticket is gone.

<a id="t325"></a>
### #325 (graphify for agents) agents read the code by grep, and the code graph is stale and reachable only by hand
The graph in `graphify-out/` covers `peacockdb-core` alone and dates from 2026-10-29. Since then,
19 commits changed 181 of its files. No git hook rebuilds it, and no agent has a tool to query it.
The `graphify` skill is installed only in the human's `~/.claude/skills/`.
- Scope the graph to `peacockdb-core`, `cpp`, `scripts` and `llm-wiki`; a `.graphifyignore`
  excludes `third_party`, `testdata` and the build trees.
- `graphify hook install` rebuilds the code part after each commit, with no LLM. Doc changes
  still need `/graphify --update`.
- Register the MCP server (`python3 -m graphify.serve graphify-out/graph.json`) in the project
  config. The researcher and the analyst use its tools (`query_graph`, `shortest_path`,
  `get_neighbors`); `graphify affected` lists what a change reaches.
- Agent instructions stay in `llm-wiki/`: no `graphify claude install`.
Done when a commit leaves the graph at HEAD, and the researcher answers a call-path question
through the MCP tools.
