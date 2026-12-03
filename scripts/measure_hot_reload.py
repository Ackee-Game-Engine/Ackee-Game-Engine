#!/usr/bin/env python3
"""Times hot reload from a source file's save to the first tick that runs the new code.

Roadmap 68e (docs/perf.md, "Hot reload, save to running code"). The script plays a developer
with `ackee run` open: it starts the project in the player with hot reload on, and then, for each
run, changes one line of a tick function, saves it, runs `ackee build` straight away (Ackee has no
source watcher: the developer's `ackee build` or the editor's Build button is the trigger), and
waits for the player to say it reloaded and for the new line to run.

The line it changes is one it adds to the tick function for the measurement and takes out again
at the end, a log line printed once per loaded copy of the module:

    Rust: { static SEEN: std::sync::Once = std::sync::Once::new(); SEEN.call_once(|| ctx.info("p68e-marker N")); }
    C++:  { static bool seen = false; if (!seen) { seen = true; ackee::log_info("p68e-marker N"); } }

Each run changes N. What it reads, all on this machine's clock:
    save          the source file's modified time after the write
    build         `ackee build`'s wall time (cargo, or CMake and MSBuild with MSVC)
    module        the built module's modified time
    reload        the player's "hot reloaded gameplay module" line, its UTC time stamp less
                  its `reload_us` (loading the shadow copy and moving the components' state)
    first tick    the "p68e-marker N" line's time stamp (the same frame's script update)

Usage:
    python3 scripts/measure_hot_reload.py <project-dir> --lang rust|cpp [--runs 5]
        [--ackee target/debug/ackee.exe] [--json out.json]

The project's source is restored when the script ends, however it ends.
"""

import argparse
import datetime
import json
import os
import queue
import re
import signal
import statistics
import subprocess
import sys
import threading
import time

SOURCES = {
    # The tick function the marker goes into, and how a marker line is written.
    'rust': (
        os.path.join('src', 'lib.rs'),
        "    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {\n",
        '        {{ static SEEN: std::sync::Once = std::sync::Once::new(); '
        'SEEN.call_once(|| ctx.info("p68e-marker {n}")); }}\n',
    ),
    'cpp': (
        os.path.join('src', 'score_manager.cpp'),
        '    void on_tick([[maybe_unused]] float dt) override {\n',
        '        {{ static bool seen = false; if (!seen) {{ seen = true; '
        'ackee::log_info("p68e-marker {n}"); }} }}\n',
    ),
}

STAMP = re.compile(r'^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?)Z')
RELOAD_US = re.compile(r'reload_us=(\d+)')


def stamp(line):
    """The UTC time a log line was written, as seconds since the epoch, or None."""
    match = STAMP.match(line.strip())
    if not match:
        return None
    text = match.group(1)
    if '.' in text:
        whole, fraction = text.split('.')
        text = whole + '.' + fraction[:6]
        parsed = datetime.datetime.strptime(text, '%Y-%m-%dT%H:%M:%S.%f')
    else:
        parsed = datetime.datetime.strptime(text, '%Y-%m-%dT%H:%M:%S')
    return parsed.replace(tzinfo=datetime.timezone.utc).timestamp()


def reader(stream, lines):
    for raw in iter(stream.readline, b''):
        lines.put((time.time(), raw.decode('utf-8', 'replace')))
    lines.put((time.time(), None))


def wait_for(lines, log, predicate, timeout):
    """Reads player lines until one matches; returns (arrival time, line)."""
    deadline = time.time() + timeout
    while True:
        left = deadline - time.time()
        if left <= 0:
            raise TimeoutError('timed out waiting for the player')
        try:
            arrived, line = lines.get(timeout=left)
        except queue.Empty:
            continue
        if line is None:
            raise RuntimeError('the player exited')
        log.write(line)
        log.flush()
        if predicate(line):
            return arrived, line


def build(ackee, project):
    started = time.time()
    result = subprocess.run([ackee, 'build', project], capture_output=True, text=True)
    ended = time.time()
    if result.returncode != 0:
        raise RuntimeError('ackee build failed:\n' + result.stdout + result.stderr)
    module = None
    for line in result.stdout.splitlines():
        if line.startswith('built '):
            module = line[len('built '):].strip()
    return started, ended, module


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('project')
    parser.add_argument('--lang', choices=sorted(SOURCES), required=True)
    parser.add_argument('--runs', type=int, default=5)
    parser.add_argument('--ackee', default='ackee')
    parser.add_argument('--json')
    parser.add_argument('--log', help='where the player\'s output goes (default: beside --json)')
    parser.add_argument('--pause', type=float, default=3.0, help='seconds between runs')
    args = parser.parse_args()

    relative, anchor, marker = SOURCES[args.lang]
    source = os.path.join(args.project, relative)
    with open(source, newline='') as f:
        original = f.read()
    newline = '\r\n' if '\r\n' in original else '\n'
    text = original.replace('\r\n', '\n')
    if text.count(anchor) != 1:
        sys.exit(f'{source}: expected the tick function `{anchor.strip()}` once')
    head, tail = text.split(anchor)

    def write(n):
        body = head + anchor + marker.format(n=n) + tail
        with open(source, 'w', newline='') as f:
            f.write(body.replace('\n', newline))
        return os.stat(source).st_mtime_ns / 1e9

    log_path = args.log or ((args.json or 'hot_reload') + '.player.log')
    results = []
    player = None
    try:
        write(0)
        _, _, module = build(args.ackee, args.project)
        player = subprocess.Popen(
            [args.ackee, 'run', args.project, '--mute'],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            creationflags=getattr(subprocess, 'CREATE_NEW_PROCESS_GROUP', 0),
            # Elsewhere a session of its own, so the player `ackee run` starts ends with it.
            start_new_session=os.name != 'nt')
        lines = queue.Queue()
        threading.Thread(target=reader, args=(player.stdout, lines), daemon=True).start()
        with open(log_path, 'w', encoding='utf-8') as log:
            wait_for(lines, log, lambda l: 'p68e-marker 0' in l, 600)
            for n in range(1, args.runs + 1):
                time.sleep(args.pause)
                saved = write(n)
                build_start, build_end, module = build(args.ackee, args.project)
                module_time = os.stat(module).st_mtime_ns / 1e9 if module else None
                _, reloaded = wait_for(
                    lines, log, lambda l: 'hot reloaded gameplay module' in l, 120)
                _, ticked = wait_for(lines, log, lambda l: f'p68e-marker {n}' in l, 120)
                reload_end = stamp(reloaded)
                reload_us = int(RELOAD_US.search(reloaded).group(1))
                reload_start = reload_end - reload_us / 1e6
                tick = stamp(ticked)
                row = {
                    'run': n,
                    'save_to_build_start_ms': (build_start - saved) * 1000,
                    'build_ms': (build_end - build_start) * 1000,
                    'save_to_module_written_ms': (module_time - saved) * 1000 if module_time else None,
                    'module_to_reload_start_ms': (reload_start - module_time) * 1000 if module_time else None,
                    'reload_ms': reload_us / 1000,
                    'reload_to_first_tick_ms': (tick - reload_end) * 1000,
                    'save_to_first_tick_ms': (tick - saved) * 1000,
                }
                results.append(row)
                print(json.dumps(row), flush=True)
    finally:
        with open(source, 'w', newline='') as f:
            f.write(original)
        if player is not None:
            # `ackee run` waits on the player it started; end both.
            if os.name == 'nt':
                subprocess.run(['taskkill', '/PID', str(player.pid), '/T', '/F'],
                               capture_output=True)
            else:
                os.killpg(player.pid, signal.SIGTERM)
            player.wait()
        # Leave the module built from the restored source, as it was.
        if results:
            build(args.ackee, args.project)

    summary = {}
    for key in results[0] if results else []:
        if key == 'run':
            continue
        values = [r[key] for r in results if r[key] is not None]
        if values:
            summary[key] = {'median': statistics.median(values), 'worst': max(values)}
    print(json.dumps(summary, indent=2))
    if args.json:
        with open(args.json, 'w') as f:
            json.dump({'runs': results, 'summary': summary}, f, indent=2)


if __name__ == '__main__':
    main()
