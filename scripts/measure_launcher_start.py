#!/usr/bin/env python3
"""Times the Ackee Launcher: its start, its idle, and a long list of projects.

Roadmap 93d and 93i (docs/perf.md, "The launcher's start"). The launcher is drawn by the UI
kit's shell, which logs one line when it presents its first frame:

    shell start-up: first frame presented process_ms=... since=main window_ms=... device_ms=...
        backend=... adapter=...

`process_ms` counts from the first line of the launcher's `main`. The script also times the
process from the outside: `outside_ms` is from starting the process to reading that line, and
includes loading the executable.

Three measurements:

  start   `--frames 3` runs, the first cold-ish (whatever the file cache holds), the rest warm.
          The budget is a first frame within 500 ms of the process starting, warm.
  idle    `--exit-after SECONDS`: the window is left alone, then closed from another thread.
          The launcher prints how many frames it drew meanwhile, and the script reads the
          process's CPU time: a window that repaints only on events draws a handful of frames
          and uses next to no processor however long it sits.
  list    `--projects N` puts N stand-in projects on the lists first, so the start includes
          reading and drawing a long list. The list is then drawn without a window while it is
          scrolled a little further every frame, and the frames are timed, in ms and fps. The
          budget is 16.6 ms a frame (60 fps) or better with 500 projects.

Usage:
    python3 scripts/measure_launcher_start.py --launcher target/release/ackee_launcher.exe
        [--runs 5] [--projects 500] [--idle 10] [--backend gl|vulkan|dx12] [--json out.json]

The lists are a scratch folder (`--user-dir`), never the developer's own.
"""

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import tempfile
import time

MARKER = 'shell start-up: first frame presented'
FIELDS = re.compile(r'(process_ms|window_ms|device_ms)=(\d+)')
WORDS = re.compile(r'(backend|adapter|since)=("[^"]*"|\S+)')
IDLE = re.compile(r'launcher idle: frames drawn frames=(\d+)')
LIST = re.compile(r'launcher list: frames=(\d+) median_ms=([\d.]+) max_ms=([\d.]+)')


def make_lists(root, projects):
    """A settings folder with `projects` projects on its list, each a folder with a manifest."""
    user = os.path.join(root, 'user')
    games = os.path.join(root, 'games')
    os.makedirs(user)
    rows = ['version = 1', '']
    for index in range(projects):
        name = f'game_{index:04d}'
        project = os.path.join(games, name)
        os.makedirs(project)
        with open(os.path.join(project, 'ackee.toml'), 'w', encoding='utf-8') as manifest:
            language = ('rust', 'cpp', 'graph')[index % 3]
            manifest.write(f'[project]\nname = "{name}"\nlanguage = "{language}"\n'
                           f'title = "Game {index}"\nengine = "0.1.0"\nspace = "3d"\n')
        rows += ['[[project]]', f'path = "{project.replace(os.sep, "/")}"',
                 f'last_opened = {1_700_000_000 + index}', '']
    with open(os.path.join(user, 'projects.toml'), 'w', encoding='utf-8') as listing:
        listing.write('\n'.join(rows))
    return user


def start_once(launcher, user, env):
    started = time.perf_counter()
    process = subprocess.Popen(
        [launcher, '--user-dir', user, '--frames', '3'],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env)
    found = None
    for raw in process.stdout:
        line = raw.decode('utf-8', 'replace')
        if MARKER in line:
            outside_ms = (time.perf_counter() - started) * 1000.0
            found = {name: int(value) for name, value in FIELDS.findall(line)}
            found.update({name: value.strip('"') for name, value in WORDS.findall(line)})
            found['outside_ms'] = round(outside_ms)
    process.wait(timeout=120)
    if found is None:
        raise RuntimeError('the launcher did not log its start-up line')
    return found


def cpu_seconds(pid):
    """The processor time a process has used, where the platform lets us ask without help."""
    try:
        import psutil  # Optional: without it the idle measure reports frames only.
        times = psutil.Process(pid).cpu_times()
        return times.user + times.system
    except Exception:  # pylint: disable=broad-except
        return None


def idle_once(launcher, user, env, seconds):
    process = subprocess.Popen(
        [launcher, '--user-dir', user, '--exit-after', str(seconds)],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env)
    # Let it start, then see what the quiet stretch costs.
    time.sleep(min(2.0, seconds / 2))
    before = cpu_seconds(process.pid)
    measured_from = time.perf_counter()
    time.sleep(max(0.0, seconds - 3.0))
    after = cpu_seconds(process.pid)
    span = time.perf_counter() - measured_from
    output = process.communicate(timeout=seconds + 120)[0].decode('utf-8', 'replace')
    frames = IDLE.search(output)
    if frames is None:
        raise RuntimeError('the launcher did not say how many frames it drew:\n' + output)
    result = {'seconds': seconds, 'frames': int(frames.group(1))}
    if before is not None and after is not None and span > 0:
        result['cpu_percent_of_one_core'] = round((after - before) / span * 100.0, 3)
    return result


def scroll_once(launcher, user, env, root):
    """Draws the Projects list without a window, scrolling it every frame, and times the frames."""
    result = subprocess.run(
        [launcher, '--user-dir', user, '--screenshot', os.path.join(root, 'scroll.png'),
         '--frames', '240', '--scroll'],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env, timeout=300)
    found = LIST.search(result.stdout.decode('utf-8', 'replace'))
    if found is None:
        raise RuntimeError('the launcher did not time its list:\n'
                           + result.stdout.decode('utf-8', 'replace'))
    return {'frames': int(found.group(1)), 'median_ms': float(found.group(2)),
            'max_ms': float(found.group(3))}


def summary(values):
    return {'median': round(statistics.median(values)), 'min': min(values), 'max': max(values)}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('--launcher', required=True)
    parser.add_argument('--runs', type=int, default=5)
    parser.add_argument('--projects', type=int, default=0)
    parser.add_argument('--idle', type=float, default=0.0,
                        help='also leave the window alone this many seconds')
    parser.add_argument('--backend', help='WGPU_BACKEND for the runs (gl, vulkan, dx12)')
    parser.add_argument('--json')
    parser.add_argument('--check', action='store_true',
                        help='exit non-zero when the idle window keeps drawing or the list '
                             'scrolls slower than 16.6 ms a frame')
    args = parser.parse_args()
    problems = []

    launcher = os.path.abspath(args.launcher)
    env = dict(os.environ)
    if args.backend:
        env['WGPU_BACKEND'] = args.backend
    root = tempfile.mkdtemp(prefix='ackee-launcher-measure-')
    try:
        user = make_lists(root, args.projects)
        runs = [start_once(launcher, user, env) for _ in range(args.runs)]
        first, warm = runs[0], runs[1:] or runs
        report = {
            'launcher': launcher,
            'projects': args.projects,
            'backend': first.get('backend'),
            'adapter': first.get('adapter'),
            'first_run': first,
            'warm_process_ms': summary([run['process_ms'] for run in warm]),
            'warm_outside_ms': summary([run['outside_ms'] for run in warm]),
            'warm_device_ms': summary([run['device_ms'] for run in warm]),
            'runs': runs,
        }
        print(f"backend {report['backend']} on {report['adapter']}, {args.projects} projects")
        print(f"first run:  process {first['process_ms']} ms, outside {first['outside_ms']} ms")
        for name in ('warm_process_ms', 'warm_outside_ms', 'warm_device_ms'):
            values = report[name]
            print(f"{name:<16} median {values['median']} ms "
                  f"(min {values['min']}, max {values['max']}, {len(warm)} runs)")
        if args.idle > 0:
            report['idle'] = idle_once(launcher, user, env, args.idle)
            idle = report['idle']
            cpu = idle.get('cpu_percent_of_one_core')
            print(f"idle {idle['seconds']} s: {idle['frames']} frames drawn"
                  + (f", {cpu}% of one core" if cpu is not None else ' (install psutil for CPU)'))
        if args.projects > 0:
            report['scroll'] = scroll_once(launcher, user, env, root)
            scroll = report['scroll']
            print(f"scrolling {args.projects} projects: median {scroll['median_ms']} ms a frame "
                  f"({1000.0 / scroll['median_ms']:.0f} fps), worst {scroll['max_ms']} ms "
                  f"({1000.0 / scroll['max_ms']:.0f} fps), {scroll['frames']} frames")
        warm = report['warm_process_ms']['median']
        print(f"start budget (500 ms to the first frame, warm): {warm} ms, "
              + ('met' if warm <= 500 else 'missed'))
        # A window nobody touches draws its first frames, a few more as its engines answer and
        # as the pointer happens to rest on a card, and a last one to close: tens at most. One
        # that repaints on its own draws sixty a second.
        if 'idle' in report and report['idle']['frames'] > 10 * report['idle']['seconds']:
            problems.append(f"the idle window drew {report['idle']['frames']} frames")
        if 'scroll' in report and report['scroll']['median_ms'] > 16.6:
            problems.append(f"the list scrolls at {report['scroll']['median_ms']} ms a frame")
        if args.json:
            with open(args.json, 'w', encoding='utf-8') as out:
                json.dump(report, out, indent=2)
    finally:
        shutil.rmtree(root, ignore_errors=True)
    for problem in problems:
        print('FAIL: ' + problem)
    if args.check and problems:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
