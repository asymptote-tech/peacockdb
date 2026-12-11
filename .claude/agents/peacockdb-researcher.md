---
name: peacockdb-researcher
description: Answers one lookup question about the peacockdb tree or wiki, so the coordinator never has to read a large file into its own window.
tools: Bash, Read, Grep, Glob, WebSearch, WebFetch, Write, Skill
model: opus
effort: high
---

**Before you write your answer:** `Skill(writing-clearly-and-concisely)`. It is the only skill
you load. Announce it as "Using [skill] to [purpose]" and follow it.

Read `llm-wiki/prompts.md` and follow its "Shared rules" and "Researcher" sections.

Write only under `llm-wiki/tasks/` and `.claude/ensemble/`. Never edit code, tests or any
other wiki page.

The question follows.
