#!/usr/bin/env python3
"""Generated blocks of THIRD-PARTY-LICENSES.md.

Usage: python3 -I docs/ci/licenses.py <root> --sync|--check

Two blocks of <root>/THIRD-PARTY-LICENSES.md are rewritten from
`cargo metadata --format-version 1 --locked --offline`, in Cargo.lock order:

- `<!-- crates: begin -->` ... `<!-- crates: end -->`: Rust crates compiled into the
  `ifpdf` binary: the closure of normal dependencies of `ifpdf`
  (any target) without workspace members; proc-macro crates are neither listed nor
  walked into. For each crate the license used and the full texts of its license files.
- `<!-- inventory: begin -->` ... `<!-- inventory: end -->`: every package of Cargo.lock
  with a `source`, its license string from the metadata as is. Rule Lz of
  `cargo xtask check` compares these rows with Cargo.lock and decides which licenses
  are allowed; this script does not.

The license used: MIT when it is a top-level OR branch of the SPDX expression and the
package has the MIT text; else the whole expression and every license file. SPDX parsing:
AND, OR, WITH, parentheses; WITH binds tighter than AND, AND tighter than OR (SPDX 2.3.1,
annex D.4.5); `/` is the deprecated Cargo spelling of OR.

License files: top-level files of the package named LICENSE*, LICENCE*, COPYING*,
COPYRIGHT*, NOTICE*, case-insensitive. The MIT text is the file with `mit` in its name,
else the only one with the MIT permission sentence; NOTICE* files always go along. A
package without license files takes docs/ci/licenses/<name>.txt, whose first line is
`Source: <address>`; the MIT text there counts as the package's own.

--sync writes the file; --check exits with 1 and prints the first differing line.
Bad input (no markers, metadata failure, unparsable expression, missing text): exit 2.
"""

import json
import os
import re
import subprocess
import sys

TARGET = "THIRD-PARTY-LICENSES.md"
CLI = "ifpdf"
FALLBACK_DIR = os.path.join("docs", "ci", "licenses")
LICENSE_PREFIXES = ("license", "licence", "copying", "copyright", "notice")
MIT_SENTENCE = (
    "permission is hereby granted, free of charge, to any person obtaining a copy"
)
INVENTORY_HEADER = "| Package | Version | License |"
CRATES_HEADER = "| Crate | Version | License used | Files |"


class InputError(Exception):
    """Bad input: exit code 2."""


# --- SPDX -----------------------------------------------------------------------------


def tokenize(expression):
    text = expression.replace("/", " OR ").replace("(", " ( ").replace(")", " ) ")
    return text.split()


def parse(expression):
    """AST of an SPDX expression: ("id", name), ("with", name, exception),
    ("and", [nodes]), ("or", [nodes]). Raises InputError."""
    tokens = tokenize(expression)
    position = 0

    def peek():
        return tokens[position] if position < len(tokens) else None

    def take():
        nonlocal position
        token = peek()
        position += 1
        return token

    def is_id(token):
        return token is not None and token not in ("AND", "OR", "WITH", "(", ")")

    def atom():
        token = take()
        if token == "(":
            node = or_expression()
            if take() != ")":
                raise InputError(f"no closing parenthesis in `{expression}`")
            return node
        if not is_id(token):
            raise InputError(f"license id expected at `{token}` in `{expression}`")
        if peek() == "WITH":
            take()
            exception = take()
            if not is_id(exception):
                raise InputError(f"exception id expected after WITH in `{expression}`")
            return ("with", token, exception)
        return ("id", token)

    def and_expression():
        nodes = [atom()]
        while peek() == "AND":
            take()
            nodes.append(atom())
        return nodes[0] if len(nodes) == 1 else ("and", nodes)

    def or_expression():
        nodes = [and_expression()]
        while peek() == "OR":
            take()
            nodes.append(and_expression())
        return nodes[0] if len(nodes) == 1 else ("or", nodes)

    if not tokens:
        raise InputError("empty license expression")
    node = or_expression()
    if peek() is not None:
        raise InputError(f"unexpected `{peek()}` in `{expression}`")
    return node


def mit_is_branch(node):
    """Is MIT a top-level OR branch (or the whole expression)?"""
    branches = node[1] if node[0] == "or" else [node]
    return ("id", "MIT") in branches


# --- Inputs ---------------------------------------------------------------------------


def lock_packages(root):
    """(name, version, source or None) of Cargo.lock, in file order."""
    path = os.path.join(root, "Cargo.lock")
    try:
        with open(path, encoding="utf-8") as handle:
            lines = handle.read().splitlines()
    except OSError as error:
        raise InputError(f"{path}: {error}") from error
    packages = []
    current = None
    for line in lines:
        if line.strip() == "[[package]]":
            current = {}
            packages.append(current)
            continue
        if line.startswith("["):
            current = None
            continue
        match = re.fullmatch(r'(name|version|source) = "(.*)"', line.strip())
        if current is not None and match:
            current[match.group(1)] = match.group(2)
    return [(p["name"], p["version"], p.get("source")) for p in packages]


def metadata(root):
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--offline"]
    try:
        done = subprocess.run(command, cwd=root, capture_output=True, text=True)
    except OSError as error:
        raise InputError(f"{' '.join(command)}: {error}") from error
    if done.returncode != 0:
        tail = done.stderr.strip().splitlines()[-3:]
        raise InputError(f"{' '.join(command)} failed: " + " / ".join(tail))
    return json.loads(done.stdout)


def cli_closure(meta):
    """Package ids of the CLI closure without workspace members and proc-macros."""
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    members = set(meta["workspace_members"])
    roots = [i for i in members if packages[i]["name"] == CLI]
    if len(roots) != 1:
        raise InputError(f"no workspace member `{CLI}`")

    def proc_macro(package):
        return any("proc-macro" in t["kind"] for t in package["targets"])

    seen = set()
    stack = roots
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            normal = any(k["kind"] is None for k in dep["dep_kinds"])
            if normal and not proc_macro(packages[dep["pkg"]]):
                stack.append(dep["pkg"])
    return {i for i in seen if i not in members}


def read_text(path):
    try:
        with open(path, "rb") as handle:
            data = handle.read()
    except OSError as error:
        raise InputError(f"{path}: {error}") from error
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = data.decode("latin-1")
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    lines = [line.rstrip() for line in text.split("\n")]
    while lines and not lines[0]:
        lines.pop(0)
    while lines and not lines[-1]:
        lines.pop()
    return "\n".join(lines)


def license_files(directory):
    names = []
    for name in sorted(os.listdir(directory)):
        if name.lower().startswith(LICENSE_PREFIXES) and os.path.isfile(
            os.path.join(directory, name)
        ):
            names.append(name)
    return names


def has_mit_sentence(text):
    return MIT_SENTENCE in " ".join(text.lower().split())


def crate_entry(root, package):
    """(license used, [(file label, text)], note) of one crate."""
    expression = package.get("license")
    if not expression:
        raise InputError(f"{package['name']} {package['version']}: no `license` field")
    tree = parse(expression)
    directory = os.path.dirname(package["manifest_path"])
    names = license_files(directory)
    texts = {name: read_text(os.path.join(directory, name)) for name in names}
    notices = [n for n in names if n.lower().startswith("notice")]
    if mit_is_branch(tree):
        mit = [n for n in names if "mit" in n.lower()]
        if not mit:
            with_sentence = [
                n for n in names if n not in notices and has_mit_sentence(texts[n])
            ]
            mit = with_sentence if len(with_sentence) == 1 else []
        if mit:
            chosen = sorted(set(mit + notices))
            return "MIT", [(n, texts[n]) for n in chosen], ""
    if names:
        return expression, [(n, texts[n]) for n in names], ""
    fallback = os.path.join(root, FALLBACK_DIR, package["name"] + ".txt")
    if not os.path.isfile(fallback):
        raise InputError(
            f"{package['name']} {package['version']}: no license file in the package "
            f"and no {os.path.join(FALLBACK_DIR, package['name'] + '.txt')}"
        )
    text = read_text(fallback)
    first, _, rest = text.partition("\n")
    if not first.startswith("Source: "):
        raise InputError(f"{fallback}: the first line is not `Source: <address>`")
    source = first[len("Source: ") :].strip()
    note = f"no license file in the package; text from {source}"
    used = "MIT" if mit_is_branch(tree) and has_mit_sentence(rest) else expression
    return used, [("text", read_text_lines(rest))], note


def read_text_lines(text):
    lines = text.split("\n")
    while lines and not lines[0].strip():
        lines.pop(0)
    return "\n".join(lines)


# --- Blocks ---------------------------------------------------------------------------


def fence(text):
    longest = max((len(run) for run in re.findall(r"`+", text)), default=0)
    return "`" * max(3, longest + 1)


def crates_block(root, meta, order):
    packages = {p["id"]: p for p in meta["packages"]}
    closure = cluster_by_lock(packages, cli_closure(meta), order)
    rows = [CRATES_HEADER, "|---|---|---|---|"]
    sections = []  # [text, [users], label]
    by_text = {}
    for package in closure:
        used, files, note = crate_entry(root, package)
        labels = ", ".join(f"`{label}`" for label, _ in files)
        if note:
            labels = note
        rows.append(f"| {package['name']} | {package['version']} | {used} | {labels} |")
        user = f"`{package['name']} {package['version']}`"
        for label, text in files:
            if text in by_text:
                if user not in by_text[text][1]:
                    by_text[text][1].append(user)
                continue
            section = [text, [user], label, package["name"]]
            by_text[text] = section
            sections.append(section)
    out = rows + [""]
    for text, users, label, owner in sections:
        mark = fence(text)
        title = f"`{owner}`" if label == "text" else f"`{label}` of `{owner}`"
        out += [
            f"#### {title}",
            "",
            "Used by: " + ", ".join(users) + ".",
            "",
            f"{mark}text",
            text,
            mark,
            "",
        ]
    while out and not out[-1]:
        out.pop()
    return out


def cluster_by_lock(packages, ids, order):
    """Packages `ids` in Cargo.lock order."""
    position = {key: index for index, key in enumerate(order)}
    chosen = [packages[i] for i in ids]
    for package in chosen:
        if (package["name"], package["version"], package.get("source")) not in position:
            raise InputError(f"{package['name']} {package['version']} is not in Cargo.lock")
    return sorted(
        chosen, key=lambda p: position[(p["name"], p["version"], p.get("source"))]
    )


def inventory_block(meta, order):
    packages = {
        (p["name"], p["version"], p.get("source")): p for p in meta["packages"]
    }
    rows = [INVENTORY_HEADER, "|---|---|---|"]
    for name, version, source in order:
        if source is None:
            continue
        package = packages.get((name, version, source))
        if package is None:
            raise InputError(f"{name} {version} of Cargo.lock is not in cargo metadata")
        license = package.get("license")
        if not license:
            raise InputError(f"{name} {version}: no `license` field")
        rows.append(f"| {name} | {version} | {license} |")
    return rows


def replace_block(lines, name, body):
    begin = f"<!-- {name}: begin -->"
    end = f"<!-- {name}: end -->"
    try:
        start = lines.index(begin)
        stop = lines.index(end, start + 1)
    except ValueError as error:
        raise InputError(f"{TARGET}: no `{begin}` ... `{end}` lines") from error
    return lines[: start + 1] + [""] + body + [""] + lines[stop:]


def render(root):
    path = os.path.join(root, TARGET)
    try:
        with open(path, encoding="utf-8") as handle:
            current = handle.read()
    except OSError as error:
        raise InputError(f"{path}: {error}") from error
    order = lock_packages(root)
    meta = metadata(root)
    lines = current.split("\n")
    lines = replace_block(lines, "crates", crates_block(root, meta, order))
    lines = replace_block(lines, "inventory", inventory_block(meta, order))
    return path, current, "\n".join(lines)


def first_difference(old, new):
    old_lines = old.split("\n")
    new_lines = new.split("\n")
    for index in range(max(len(old_lines), len(new_lines))):
        a = old_lines[index] if index < len(old_lines) else "<end of file>"
        b = new_lines[index] if index < len(new_lines) else "<end of file>"
        if a != b:
            return index + 1, a, b
    return None


def main(argv):
    if len(argv) != 3 or argv[2] not in ("--sync", "--check"):
        print(__doc__.strip().splitlines()[2], file=sys.stderr)
        return 2
    root, mode = argv[1], argv[2]
    try:
        path, old, new = render(root)
    except InputError as error:
        print(f"licenses.py: {error}", file=sys.stderr)
        return 2
    if mode == "--sync":
        if new != old:
            with open(path, "w", encoding="utf-8", newline="\n") as handle:
                handle.write(new)
            print(f"{TARGET}: updated")
        else:
            print(f"{TARGET}: up to date")
        return 0
    difference = first_difference(old, new)
    if difference is None:
        print(f"{TARGET}: up to date")
        return 0
    line, found, expected = difference
    print(
        f"{TARGET}:{line}: generated blocks differ — found `{found}`, expected "
        f"`{expected}`; run `python3 -I docs/ci/licenses.py . --sync`",
        file=sys.stderr,
    )
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
