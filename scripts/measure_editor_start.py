#!/usr/bin/env python3
"""Times the editor's start, from launch to the first frame of its UI with a project open.

Roadmap 68e (docs/perf.md, "The editor's start"). The editor logs one line when it presents its
first frame (`crates/ackee_editor/src/window.rs`):

    editor start-up: first frame presented renderer_ms=... project_ms=... first_frame_ms=...

`renderer_ms` is the window, the GPU device and the renderer; `project_ms` adds the project, its
module and its scene (`Editor::new`); `first_frame_ms` adds the first UI frame. All three count
from the editor's own `run_with_launch`, so the script also times the process from the outside:
`process_ms` is from starting the process to reading that line, and includes loading the
executable and everything before `main`.

Warm runs launch the same files again straight away. A cold run cannot empty Windows' file cache
without administrator rights, so each one copies the editor, the module and the project into a
new directory with `robocopy /J` (unbuffered I/O, which leaves the copies out of the cache) and
starts from there. What stays cached is the rest: the system's and the GPU driver's libraries.
`--empty-pipeline-cache` points LOCALAPPDATA at a new directory as well, so the engine's
pipeline cache starts empty too (the driver's own shader cache is not moved).

Usage:
    python3 scripts/measure_editor_start.py --editor target/release/ackee_editor.exe
        --project samples/villa_rust --assets samples/villa_assets --module villa_rust.dll
        [--mode warm|cold] [--empty-pipeline-cache] [--runs 5] [--cold-root DIR] [--json out.json]
"""

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import time

FIELDS = re.compile(r'(renderer_ms|project_ms|first_frame_ms)=(\d+)')
MARKER = 'editor start-up: first frame presented'


def unbuffered_copy(source, destination):
    """Copies a file or a directory tree with robocopy /J, which leaves it out of the cache."""
    if os.path.isdir(source):
        args = ['robocopy', source, destination, '/E', '/J', '/NFL', '/NDL', '/NJH', '/NJS', '/NP',
                '/XD', 'target', 'build', 'build-release', 'dist', '.ackee']
    else:
        args = ['robocopy', os.path.dirname(source), destination, os.path.basename(source),
                '/J', '/NFL', '/NDL', '/NJH', '/NJS', '/NP']
    result = subprocess.run(args, capture_output=True, text=True)
    # robocopy: 0-7 is success (1 = files copied), 8 and up is failure.
    if result.returncode >= 8:
        raise RuntimeError('robocopy failed:\n' + result.stdout + result.stderr)


def launch(editor, project, module, env):
    started = time.perf_counter()
    process = subprocess.Popen(
        [editor, '--project', project, '--module', module, '--mute', '--frames', '30'],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env)
    found = None
    output = []
    for raw in iter(process.stdout.readline, b''):
        line = raw.decode('utf-8', 'replace')
        output.append(line)
        if found is None and MARKER in line:
            found = (time.perf_counter() - started) * 1000, dict(
                (k, int(v)) for k, v in FIELDS.findall(line))
    process.wait()
    if found is None:
        raise RuntimeError('the editor never presented a frame:\n' + ''.join(output[-40:]))
    process_ms, fields = found
    return {'process_ms': process_ms, **fields}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('--editor', required=True)
    parser.add_argument('--project', required=True)
    parser.add_argument('--assets', action='append', default=[],
                        help='directories the project names beside it (copied for cold runs)')
    parser.add_argument('--module', required=True)
    parser.add_argument('--mode', choices=['warm', 'cold'], default='warm')
    parser.add_argument('--empty-pipeline-cache', action='store_true')
    parser.add_argument('--runs', type=int, default=5)
    parser.add_argument('--cold-root', help='where cold copies go (default: beside the project)')
    parser.add_argument('--json')
    args = parser.parse_args()

    root = args.cold_root or os.path.join(os.path.dirname(os.path.abspath(args.project)), '_cold')
    results = []
    if args.mode == 'warm':
        # One launch first, so every timed one follows another.
        launch(args.editor, args.project, args.module, dict(os.environ))
    for n in range(1, args.runs + 1):
        env = dict(os.environ)
        editor, project, module = args.editor, args.project, args.module
        run_dir = None
        if args.mode == 'cold' or args.empty_pipeline_cache:
            run_dir = os.path.join(root, f'run{n}_{int(time.time())}')
            os.makedirs(run_dir)
        if args.mode == 'cold':
            bin_dir = os.path.join(run_dir, 'bin')
            unbuffered_copy(os.path.abspath(args.editor), bin_dir)
            unbuffered_copy(os.path.abspath(args.module), bin_dir)
            samples = os.path.join(run_dir, 'samples')
            for directory in [args.project] + args.assets:
                name = os.path.basename(os.path.normpath(directory))
                unbuffered_copy(os.path.abspath(directory), os.path.join(samples, name))
            editor = os.path.join(bin_dir, os.path.basename(args.editor))
            module = os.path.join(bin_dir, os.path.basename(args.module))
            project = os.path.join(samples, os.path.basename(os.path.normpath(args.project)))
            # Let the copy's own I/O finish before the clock starts.
            time.sleep(2)
        if args.empty_pipeline_cache:
            local = os.path.join(run_dir, 'localappdata')
            os.makedirs(local)
            env['LOCALAPPDATA'] = local
        row = {'run': n, **launch(editor, project, module, env)}
        results.append(row)
        print(json.dumps(row), flush=True)
        if run_dir is not None:
            shutil.rmtree(run_dir, ignore_errors=True)

    summary = {}
    for key in ('process_ms', 'renderer_ms', 'project_ms', 'first_frame_ms'):
        values = [r[key] for r in results if key in r]
        if values:
            summary[key] = {'median': statistics.median(values), 'worst': max(values)}
    print(json.dumps(summary, indent=2))
    if args.json:
        with open(args.json, 'w') as f:
            json.dump({'mode': args.mode, 'empty_pipeline_cache': args.empty_pipeline_cache,
                       'runs': results, 'summary': summary}, f, indent=2)


if __name__ == '__main__':
    main()
