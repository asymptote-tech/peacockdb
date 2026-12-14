"""The mechanical check of "Writing reports" over the report and the design.

    python3 check_report.py

1. Every relative link resolves to a file, and every `#anchor` to a heading of it.
2. Every number of the report and the design is in an output file under `out/`, or in
   `CONSTANTS` with its source. The report's section 8 and appendices A and B hold published
   numbers and are not checked; code spans, file lines and section numbers are not results.
3. No bold-defined term is used before its definition, in prose or in a table. A bold term can
   break across lines. The title and the text before the first section do not count.
4. No sentence outside tables, code and lists of sources is longer than 25 words, and no
   paragraph has more than 6 sentences.
Prints each finding and exits 1 if there is one.
"""

import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
WIKI = HERE.parents[1]
DOCS = (WIKI / "reports" / "batch-loading.md", WIKI / "designs" / "batch-loading.md")
MAX_WORDS = 25
MAX_SENTENCES = 6
NUMBER = re.compile(r"(?<![\w.])\d[\d,]*(?:\.\d+)?")
# Numbers that are settings or published facts, not results of a script, with their source.
CONSTANTS = {
    "10": "the target, 10 times the bar; 10 MB, the small-read limit (load_parts.py)",
    "1.5": "an assumed rung", "2": "an assumed rung; counts in prose",
    "128": "DuckDB's cores", "40": "sf40; a byte limit", "50": "a byte limit; 50 MB size class",
    "62.1": "the cap budget, GiB", "69": "the pool, GiB", "122,880": "rows per row group",
    "3,072": "rows per row group", "1.00": "optimizer-port-design.md, section 2",
    "1.001": "optimizer-port-design.md, section 2", "3.35": "the H100's HBM peak, TB/s",
    "0.05": "the printed precision of the width error", "92.8": "query-batching.md, merge estimate",
    "11.1": "query-batching.md, pipelining estimate, s",
    "0": "query-batching.md, merge estimate; zero load time",
    "16": "bytes of a DECIMAL128", "100": "sf100", "2.5": "sf100 / sf40",
    "135cbe82": "the base commit", "25.02.02": "cuDF version", "580.173.02": "driver version",
    "12.2": "CUDA version", "1.5.4": "DuckDB version", "3.13": "Python version",
    "3.0.6": "pandas version", "25.0.1": "pyarrow version", "2.5.4": "numpy version",
    "80": "H100 80GB", "1": "counts in prose", "3": "counts in prose", "4": "counts in prose",
    "5": "counts in prose", "6": "counts in prose", "7": "counts in prose", "8": "counts in prose",
    "9": "section numbers", "11": "section numbers", "2026-12-13": "the date read",
    "1,689": "execution.txt, HBM traffic GB", "7,185": "execution.txt, HBM traffic GB",
}
# The report's sections of published numbers; the design has none.
UNCHECKED = ("## 8.", "## Appendix A", "## Appendix B")


def links(path, text):
    out = []
    for target in re.findall(r"\]\(([^)]+)\)", text):
        if re.match(r"\w+:", target):
            continue
        file, _, anchor = target.partition("#")
        dest = (path.parent / file).resolve() if file else path
        if not dest.exists():
            out.append(f"{path.name}: link {target} does not resolve")
        elif anchor and dest.suffix == ".md":
            slugs = {re.sub(r"[^\w\- ]", "", h.lower()).strip().replace(" ", "-")
                     for h in re.findall(r"^#+ (.*)$", dest.read_text(), re.M)}
            if anchor not in slugs:
                out.append(f"{path.name}: anchor {target} not found")
    return out


def known_numbers():
    found = set()
    for f in (HERE / "out").glob("*.txt"):
        for n in NUMBER.findall(f.read_text()):
            found |= {n, n.replace(",", "")}
            if "." in n:
                found.add(n.rstrip("0").rstrip("."))
    return found


def unchecked_for(path):
    """Only the report has sections of published numbers."""
    return UNCHECKED if path.parent.name == "reports" else ()


def checked_text(text, unchecked=()):
    """The report without its unchecked sections, code spans, links, paths and section numbers."""
    keep, on = [], True
    for line in text.splitlines():
        if line.startswith("## "):
            on = not unchecked or not line.startswith(unchecked)
        if on:
            keep.append(line)
    body = "\n".join(keep)
    body = re.sub(r"`[^`]*`", " ", body)
    body = re.sub(r"\]\([^)]*\)", "]", body)
    body = re.sub(r"^#+ .*$", " ", body, flags=re.M)
    body = re.sub(r"(?i:sections?|steps?|stages?|rung)\s+[\d.]+(?:\s+and\s+[\d.]+)?", " ", body)
    body = re.sub(r"\b(?:sf|q|rg)\d+\b", " ", body)
    return body


def numbers(name, text, known=None, unchecked=()):
    known = known_numbers() if known is None else known
    out = []
    body = checked_text(text, unchecked)
    for raw in NUMBER.findall(body):
        n = raw.rstrip(",")
        if n not in known and n.replace(",", "") not in known and n not in CONSTANTS:
            out.append(f"{name}: number {n} is in no output file")
    for span in re.findall(r"\[(\d[\d,.]*-\d[\d,.]*)\]", body):
        low, high = span.split("-")
        if low.replace(",", "") not in known or high.replace(",", "") not in known:
            out.append(f"{name}: range [{span}] is in no output file")
    return sorted(set(out))


def prose(text):
    """Lines of prose: no tables, code, headings or source lists."""
    out, code, on = [], False, True
    for line in text.splitlines():
        if line.startswith("```"):
            code = not code
            continue
        if line.startswith("## "):
            on = not line.startswith(("## Appendix A", "## Appendix C", "## Appendix D",
                                      "## Glossary"))
        if code or not on or line.startswith(("|", "#")):
            out.append("")
            continue
        out.append(line)
    return "\n".join(out)


def term_text(text):
    """The text after the title, with table cells as plain text and each line break as a space."""
    keep, code, on = [], False, True
    for line in text[text.find("\n## "):].splitlines():
        if line.startswith("```"):
            code = not code
            continue
        if line.startswith("## "):
            on = not line.startswith(("## Appendix A", "## Appendix C", "## Appendix D",
                                      "## Glossary"))
        if code or not on or line.startswith("#") or re.match(r"^\|[-:| ]+\|$", line):
            continue
        keep.append(line.replace("|", " ") if line.startswith("|") else line)
    return " ".join(" ".join(keep).split())


def terms(name, text):
    out = []
    flat = term_text(text)
    # A bold label that ends in a full stop opens a list item; it defines nothing.
    for term in dict.fromkeys(t for t in re.findall(r"\*\*([^*]+)\*\*", flat)
                              if not t.endswith(".")):
        defined = flat.find(f"**{term}**")
        pattern = re.compile(rf"(?<![\w*-]){re.escape(term)}(?![\w*-])", re.I)
        first = next((m.start() for m in pattern.finditer(flat)), None)
        if first is not None and first < defined:
            out.append(f"{name}: '{term}' is used before its definition: "
                       f"...{flat[max(0, first - 40):first + 40]}...")
    return out


def sentences(path, text):
    out = []
    for block in re.split(r"\n\s*\n|\n(?=\s*(?:-|\d+\.) )", prose(text)):
        flat = " ".join(block.split())
        flat = re.sub(r"<[^>]+>|\([^)]*\)", lambda m: m.group(0).replace(".", ""), flat)
        split = [x for x in re.split(r"(?:(?<=[.?])|(?<=[.?]\*\*))\s+(?=[A-Z*`\[])", flat) if x]
        if len(split) > MAX_SENTENCES:
            out.append(f"{path.name}: paragraph of {len(split)} sentences: {flat[:90]}...")
        for sentence in re.split(r"(?:(?<=[.:?])|(?<=[.:?]\*\*))\s+(?=[A-Z*`\[])", flat):
            words = [w for w in sentence.split() if re.search(r"\w", w)]
            if len(words) > MAX_WORDS:
                out.append(f"{path.name}: {len(words)} words: {sentence[:90]}...")
    return out


def main():
    findings = []
    for path in DOCS:
        text = path.read_text()
        findings += (links(path, text) + terms(path.name, text) + sentences(path, text)
                     + numbers(path.name, text, unchecked=unchecked_for(path)))
    for f in findings:
        print(f)
    print(f"{len(findings)} findings")
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main())
