# /// script
# requires-python = ">=3.10"
# dependencies = ["lizard==1.17.31", "tree-sitter-language-pack==0.9.0"]
# ///
"""Read-only PR map. Run with uv run --script pr_report.py PR_URL."""
import json
import os
import re
import subprocess
import sys
from collections import Counter
from functools import lru_cache
from pathlib import Path
from urllib.parse import quote

import lizard
from tree_sitter_language_pack import get_parser

LANG = dict(py="python", js="javascript", jsx="javascript", ts="typescript", tsx="tsx",
            go="go", rs="rust", java="java", cs="csharp", swift="swift", cpp="cpp",
            hpp="cpp", c="c", h="c")
DECL = set("""class_definition class_declaration interface_declaration type_alias_declaration
    type_spec struct_item enum_item type_item record_declaration struct_declaration
    enum_declaration class_specifier struct_specifier""".split())
FIELDS = set("""field_declaration property_signature public_field_definition field_definition
    property_declaration enum_variant enum_constant enum_assignment enum_entry
    required_parameter optional_parameter""".split())
TEST = re.compile(r"(^|[./_-])(__tests__|tests?|specs?)([./_-]|$)|(?-i:Test)\w*\.", re.I)
LIMIT = 1_000_000


def run(*args):
    return subprocess.check_output(args, timeout=45, stderr=subprocess.PIPE)


def git(*args):
    return run("git", *args)


def api(path):
    return json.loads(run("gh", "api", "--hostname", "github.com", path))


def local_changes(base, head):
    parts = iter(git("diff", "--no-ext-diff", "--no-textconv", "--name-status",
                     "-z", "-M", base, head, "--").decode().split("\0"))
    for status in parts:
        if not status:
            break
        path = next(parts)
        yield (None if status == "A" else path,
               None if status == "D" else next(parts) if status.startswith("R") else path)


def revisions(url):
    owner, repo, _, number = url.split("/")[3:]
    root = f"repos/{owner}/{repo}"
    pull = f"{root}/pulls/{number}"
    pr = api(pull)
    head, tip = pr["head"]["sha"], pr["base"]["sha"]
    try:
        base = git("merge-base", tip, head).decode().strip()
        changes = list(local_changes(base, head))
        if len(changes) == pr["changed_files"]:
            return pr["title"], base, head, changes, None
    except subprocess.CalledProcessError:
        pass
    # A tracked PR can belong to a different repository from the focused pane.
    base = api(f"{root}/compare/{tip}...{head}?per_page=1")["merge_base_commit"]["sha"]
    changes = []
    for page in range(1, 31):
        files = api(f"{pull}/files?per_page=100&page={page}")
        for f in files:
            path = f["filename"]
            changes.append((None if f["status"] == "added" else f.get("previous_filename", path),
                            None if f["status"] == "removed" else path))
        if len(files) < 100:
            break
    if len(changes) != pr["changed_files"]:
        raise ValueError("Incomplete GitHub file list. Fetch both commits locally and retry.")
    current = api(pull)
    if (current["base"]["sha"], current["head"]["sha"]) != (tip, head):
        raise ValueError("PR changed during analysis. Reopen the report.")
    return pr["title"], base, head, changes, root


def source(root, rev, path):
    if not path:
        return ""
    if root:
        data = run("gh", "api", "--hostname", "github.com", "-H",
                   "Accept: application/vnd.github.raw+json",
                   f"{root}/contents/{quote(path)}?ref={rev}")
    else:
        if int(git("cat-file", "-s", rev + ":" + path)) > LIMIT:
            raise ValueError("large file")
        data = git("cat-file", "blob", rev + ":" + path)
    if len(data) > LIMIT or b"\0" in data:
        raise ValueError("large or binary file")
    return data.decode()


def language(path):
    return LANG.get(Path(path or "").suffix[1:])


@lru_cache(None)
def parser(lang):
    return get_parser(lang)


def compact(node):
    return " ".join(node.text.decode().split())


def models(path, code):
    if not code or not language(path):
        return {}
    stack = [parser(language(path)).parse(code.encode()).root_node]
    result = {}
    while stack:
        node = stack.pop()
        stack.extend(reversed(node.named_children))
        if node.type not in DECL:
            continue
        name = node.child_by_field_name("name")
        if not name:
            continue
        body = (node.child_by_field_name("body") or node.child_by_field_name("value")
                or node.child_by_field_name("type"))
        if body and body.type in ("struct_type", "interface_type") and body.named_children:
            body = body.named_children[-1]
        signature = node.text[:body.start_byte-node.start_byte] if body else node.text
        fields = set()
        if body:
            for child in body.named_children:
                if child.type in FIELDS or (child.type == "expression_statement"
                        and child.named_children and child.named_children[0].type == "assignment"):
                    fields.add(compact(child).rstrip(";,"))
            if body.type not in ("block", "class_body", "interface_body", "declaration_list",
                                 "field_declaration_list", "object_type") and not fields:
                fields.add(compact(body))
        result[compact(name)] = (" ".join(signature.decode().split()), fields)
    return result


def complexity(path, code):
    scores = Counter()
    if code and lizard.get_reader_for(path):
        for fn in lizard.analyze_file.analyze_source_code(path, code).function_list:
            scores[fn.name] += fn.cyclomatic_complexity
    return scores


def references(rev, name, path, root, texts):
    if root:
        return sorted(p for (r, p), code in texts.items() if r == rev and p != path
                      and re.search(rf"\b{name}\b", code))
    try:
        hits = git("grep", "-IlzwF", "-e", name, rev, "--", *("*."+e for e in LANG))
    except subprocess.CalledProcessError as exc:
        if exc.returncode == 1:
            return []
        raise
    return sorted(p for item in hits.decode().split("\0") if item
                  and (p := item.partition(":")[2]) != path)


def report(title, base, head, changes, root=None):
    totals = [0, 0]
    moves, shapes, skipped, tests = [], [], [], []
    texts = {}
    measured = 0
    for old, new in changes:
        path = new or old
        if TEST.search(path):
            tests.append(path)
        if not any(p and (language(p) or lizard.get_reader_for(p)) for p in (old, new)):
            skipped.append(path)
            continue
        try:
            before, after = source(root, base, old), source(root, head, new)
            a, b = complexity(old, before), complexity(new, after)
            left, right = models(old, before), models(new, after)
        except (ValueError, subprocess.CalledProcessError):
            skipped.append(path)
            continue
        if root:
            texts[base, old], texts[head, new] = before, after
        measured += 1
        totals[0] += sum(a.values())
        totals[1] += sum(b.values())
        for fn in a.keys() | b.keys():
            if a[fn] != b[fn]:
                moves.append((b[fn]-a[fn], path, fn, a[fn], b[fn]))
        for name in sorted(left.keys() | right.keys()):
            if left.get(name) == right.get(name):
                continue
            prev, removed = left.get(name, ("", set()))
            now, added = right.get(name, ("", set()))
            shapes.append((name, new if now else old, head if now else base,
                           prev, now, removed-added, added-removed))

    start, end = totals
    up = sum(max(0, m[0]) for m in moves)
    out = [title, f"{base[:9]} → {head[:9]}    {len(changes)} files    {len(tests)} test paths",
           "", "01   CYCLOMATIC COMPLEXITY"]
    if measured:
        out += [f"     {start} → {end}   net {end-start:+}    ↑ {up}   ↓ {up+start-end}",
                f"     Lizard estimate · function totals across {measured} changed files, including tests",
                "     New functions start at 1. Same-name functions are grouped per file."]
    else:
        out.append("     No measurable files.")
    moves.sort(key=lambda m: (-m[0], m[1], m[2]))
    for delta, path, fn, a, b in moves[:12]:
        out.append(f"     {delta:+4}  {a:3} → {b:<3}  {fn}  ·  {path}")
    if len(moves) > 12:
        out.append(f"     … {len(moves)-12} more function changes")
    out += ["", "02   MODEL MAP" if shapes else "02   FUNCTION MAP", "     Name matches in " +
            ("changed files only (remote)" if root else "tracked source files") +
            " · possible uses, not resolved calls"]
    if not shapes:
        out.append("     No supported type changes. Showing functions with complexity changes.")
        for _, path, fn, a, b in sorted(moves, key=lambda m: -abs(m[0])):
            if TEST.search(path) or not re.fullmatch(r"[A-Za-z_]\w{2,}", fn):
                continue
            shapes.append((fn, path, head if b else base, fn if a else "", fn if b else "", [], []))
            if len(shapes) == 5:
                break
        if not shapes:
            out[-1] = "     No supported model or named production function changes to map."
    names = {n for n, *_ in shapes}
    for i, (name, path, rev, prev, now, removed, added) in enumerate(shapes):
        state = "NEW" if not prev else "REMOVED" if not now else "EDITED"
        out += ["", f"     {state}  {(now or prev)[:120]}  ·  {path}"]
        linked = sorted((names - {name}) & set(re.findall(r"\w+", " ".join([now, *added]))))
        if linked:
            out.append("       ├─ mentions → " + ", ".join(linked[:8]))
        if prev and now and prev != now:
            out.append("       │ was " + prev[:120])
        for sign, fields in [("−", removed), ("+", added)]:
            for field in sorted(fields)[:8]:
                out.append(f"       ├─ {sign} {field[:100]}")
            if len(fields) > 8:
                out.append(f"       ├─ {len(fields)-8} more ({sign})")
        if i < 12 and re.fullmatch(r"[A-Za-z_]\w{2,}", name):
            refs = references(rev, name, path, root, texts)
            out.append(f"       └─ {len(refs)} other files mention {name}" +
                       (" (before removal)" if not now else ""))
            for j, p in enumerate(refs[:5]):
                out.append("          " + ("└─ " if j == min(4, len(refs)-1) else "├─ ") + p)
    if len(shapes) > 12:
        out.append("     References sampled for the first 12 models.")
    out += ["", "03   CHANGE SURFACE"]
    areas = Counter(str(Path(new or old).parent) for old, new in changes)
    for area, count in areas.most_common(10):
        out.append(f"     {count:3}  {'━'*min(count,20)}  {area}/")
    out += ["", "     Test paths (filename heuristic)"] + ["     " + p for p in tests]
    if not tests:
        out.append("     None detected")
    if skipped:
        out += ["", f"     Excluded {len(skipped)} unsupported, unreadable or large files"]
        out.extend("     " + p for p in skipped)
    return "\n".join(out)


if __name__ == "__main__":
    print("Reading PR revisions…", flush=True)
    try:
        try:
            os.chdir(git("rev-parse", "--show-toplevel").decode().strip())
        except subprocess.CalledProcessError:
            pass
        title, *args = revisions(sys.argv[1])
        print("Analyzing changed files…", flush=True)
        body = report(title, *args)
    except (subprocess.SubprocessError, ValueError, OSError) as exc:
        sys.exit(f"Could not analyze PR: {exc}")
    body = re.sub(r"[\x00-\x09\x0b-\x1f\x7f-\x9f]", " ", body)
    body = re.sub(r"(?m)^( +)([+-]\d+)(?=  )",
                  lambda m: m[1] + ("\033[33m" if m[2][0] == "+" else "\033[32m")
                  + m[2] + "\033[0m", body)
    body = re.sub(r"(?m)^\d\d   .+$", "\033[1;36m" + r"\g<0>" + "\033[0m", body)
    subprocess.run(["less", "-R", "-P PR report   / search   g/G top/end   q close"],
                   input=body + "\n", text=True, check=True)
