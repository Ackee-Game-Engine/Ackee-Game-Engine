#!/usr/bin/env python3
"""Counts `unsafe` blocks in the workspace's Rust code, per crate, and holds them to a baseline.

Phase 68f (ADR 0123): the scripting ABI's host shims are generated from one table, so a new
ABI call adds a row and no `unsafe` block. This script is the check that keeps it so: CI runs
it, and a crate whose count of `unsafe { ... }` blocks rises above its baseline fails the step
unless `scripts/unsafe-allow.toml` has an entry for that crate naming how many more it may have
and why. A count that falls is reported, so the baseline can be lowered with `--update`.

Usage:
    python3 scripts/count_unsafe.py              check against the baseline (exit 1 on a rise)
    python3 scripts/count_unsafe.py --report     print every crate's counts
    python3 scripts/count_unsafe.py --update     rewrite the baseline from the tree
    python3 scripts/count_unsafe.py --rev REV    count a git revision instead (with --report)

Counted: `unsafe` followed by a block (`unsafe {`), after comments, string and character
literals are removed, in every `.rs` file under `crates/` and `sdk/` (build output and
`third_party/` excluded). Also reported, not checked: `unsafe fn` and `unsafe impl`.
"""

import argparse
import io
import json
import os
import re
import subprocess
import sys
import tarfile

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
BASELINE = os.path.join(ROOT, 'scripts', 'unsafe-baseline.json')
ALLOW = os.path.join(ROOT, 'scripts', 'unsafe-allow.toml')
TOPS = ('crates', 'sdk')
SKIP_DIRS = {'target', 'third_party', '.git', 'node_modules'}

BLOCK = re.compile(r'\bunsafe\s*\{')
UNSAFE_FN = re.compile(r'\bunsafe\s+(?:extern\s+"[^"]*"\s+)?fn\b')
UNSAFE_IMPL = re.compile(r'\bunsafe\s+impl\b')


def strip(source):
    """The source with comments, string literals and character literals blanked out."""
    out = []
    i, n = 0, len(source)
    while i < n:
        c = source[i]
        nxt = source[i + 1] if i + 1 < n else ''
        if c == '/' and nxt == '/':
            j = source.find('\n', i)
            i = n if j < 0 else j
            continue
        if c == '/' and nxt == '*':
            depth, i = 1, i + 2
            while i < n and depth:
                if source.startswith('/*', i):
                    depth, i = depth + 1, i + 2
                elif source.startswith('*/', i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
            out.append(' ')
            continue
        m = re.match(r'b?r(#*)"', source[i:i + 260]) if c in 'rb' and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == '_')) else None
        if m:
            end = source.find('"' + m.group(1), i + m.end())
            i = n if end < 0 else end + 1 + len(m.group(1))
            out.append('""')
            continue
        if c == '"':
            i += 1
            while i < n and source[i] != '"':
                i += 2 if source[i] == '\\' else 1
            i += 1
            out.append('""')
            continue
        if c == "'":
            m = re.match(r"'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'\n])'", source[i:i + 14])
            if m:
                i += m.end()
                out.append("' '")
                continue
        out.append(c)
        i += 1
    return ''.join(out)


def count(source):
    code = strip(source)
    return (len(BLOCK.findall(code)), len(UNSAFE_FN.findall(code)), len(UNSAFE_IMPL.findall(code)))


def crate_of(path, manifests):
    """The nearest directory above `path` (relative, '/'-separated) with a Cargo.toml."""
    parts = path.split('/')[:-1]
    while parts:
        candidate = '/'.join(parts)
        if candidate in manifests:
            return candidate
        parts.pop()
    return path.split('/')[0]


def files_in_tree():
    for top in TOPS:
        for dirpath, dirnames, filenames in os.walk(os.path.join(ROOT, top)):
            dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
            for name in filenames:
                full = os.path.join(dirpath, name)
                rel = os.path.relpath(full, ROOT).replace(os.sep, '/')
                if name.endswith('.rs') or name == 'Cargo.toml':
                    yield rel, (lambda f=full: open(f, encoding='utf-8', errors='replace').read())


def files_at(rev):
    data = subprocess.run(['git', '-C', ROOT, 'archive', '--format=tar', rev, *TOPS],
                          check=True, capture_output=True).stdout
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        for member in tar.getmembers():
            if not member.isfile():
                continue
            parts = member.name.split('/')
            if any(p in SKIP_DIRS for p in parts):
                continue
            if member.name.endswith('.rs') or parts[-1] == 'Cargo.toml':
                content = tar.extractfile(member).read().decode('utf-8', errors='replace')
                yield member.name, (lambda c=content: c)


def tally(files):
    files = list(files)
    manifests = {p.rsplit('/', 1)[0] for p, _ in files if p.endswith('/Cargo.toml')}
    crates = {}
    for path, read in files:
        if not path.endswith('.rs'):
            continue
        blocks, fns, impls = count(read())
        entry = crates.setdefault(crate_of(path, manifests), [0, 0, 0])
        entry[0] += blocks
        entry[1] += fns
        entry[2] += impls
    return crates


def load_allow():
    """`[[allow]]` tables with `crate`, `extra` and `reason` (a small TOML subset, so the
    script needs nothing beyond the standard library on any Python 3)."""
    if not os.path.exists(ALLOW):
        return []
    entries, current = [], None
    for raw in open(ALLOW, encoding='utf-8'):
        line = raw.strip()
        if not line or line.startswith('#'):
            continue
        if line.split('#', 1)[0].strip() == '[[allow]]':
            current = {}
            entries.append(current)
            continue
        key, _, value = line.partition('=')
        key, value = key.strip(), value.strip()
        if current is None or not key or not value:
            sys.exit(f'{ALLOW}: unexpected line: {raw.rstrip()}')
        try:
            if value.startswith('"'):
                value, _ = json.JSONDecoder().raw_decode(value)
            else:
                value = int(value.split('#', 1)[0].strip())
        except ValueError:
            sys.exit(f'{ALLOW}: bad value: {raw.rstrip()}')
        current[key] = value
    for entry in entries:
        if not isinstance(entry.get('crate'), str) or not isinstance(entry.get('extra'), int) \
                or not str(entry.get('reason', '')).strip():
            sys.exit(f'{ALLOW}: every [[allow]] needs crate, extra and a reason: {entry}')
    return entries


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('--report', action='store_true')
    parser.add_argument('--update', action='store_true')
    parser.add_argument('--rev')
    args = parser.parse_args()

    crates = tally(files_at(args.rev) if args.rev else files_in_tree())
    total = [sum(v[i] for v in crates.values()) for i in range(3)]

    if args.report or args.rev:
        print(f'{"crate":56} {"blocks":>7} {"fns":>6} {"impls":>6}')
        for name in sorted(crates):
            b, f, i = crates[name]
            if b or f or i:
                print(f'{name:56} {b:7} {f:6} {i:6}')
        print(f'{"total":56} {total[0]:7} {total[1]:6} {total[2]:6}')
        return 0

    if args.update:
        baseline = {'unsafe_blocks': {k: v[0] for k, v in sorted(crates.items()) if v[0]}}
        with open(BASELINE, 'w', encoding='utf-8', newline='\n') as f:
            json.dump(baseline, f, indent=2, sort_keys=True)
            f.write('\n')
        print(f'wrote {os.path.relpath(BASELINE, ROOT)}: {total[0]} unsafe blocks')
        return 0

    baseline = json.load(open(BASELINE, encoding='utf-8'))['unsafe_blocks']
    allowed = {}
    for entry in load_allow():
        allowed[entry['crate']] = allowed.get(entry['crate'], 0) + entry['extra']
    failed = False
    for name in sorted(set(crates) | set(baseline)):
        now = crates.get(name, [0])[0]
        was = baseline.get(name, 0)
        limit = was + allowed.get(name, 0)
        if now > limit:
            failed = True
            print(f'FAIL {name}: {now} unsafe blocks, baseline {was}'
                  + (f' + {allowed[name]} allowed' if name in allowed else '')
                  + f'. Remove the new ones (a scripting ABI call is a row of'
                  f' crates/ackee_script_host/src/abi_table.rs, with no unsafe of its own), or'
                  f' add an [[allow]] entry to scripts/unsafe-allow.toml naming why.')
        elif now < was:
            print(f'note {name}: {now} unsafe blocks, down from {was}; run with --update to'
                  f' lower the baseline')
    print(f'{total[0]} unsafe blocks in {len([c for c in crates.values() if c[0]])} crates'
          f' (baseline {sum(baseline.values())})')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
