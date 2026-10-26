# ADR 0074: Crash reports and telemetry

- **Status:** Accepted (Phase 29, ABI 1.21)
- **Date:** 2026-10-03

## Context
A packaged game that crashed left nothing behind: the engine logged to the console only, there
was no panic hook, and a native fault ended the process without a word. Fogbound is going to
Steam, onto hardware no one working on it has, and "it closed on wave 7" is not something a bug
can be found from.

The engine already catches panics on purpose in several places — at the C ABI boundary
(`ackee_script_host::api`), in the VFS's I/O workers, and inside Rust modules' own SDK — and
carries the panics of the worker pool and the render thread back to the main thread. Any design
has to tell those apart from a panic that ends the run.

## Decision

### Every windowed run writes a log file
`ackee_core::log::init_game` installs the console logger as before, keeps the last 500 lines in
memory, and writes the run's log to `<dir>/<start time, UTC>.log`, deleting the oldest so ten
remain. The player passes a directory only for a windowed run: screenshot, capture and
simulation runs are run by the hundred by parity and the tests and keep to the console.

### Where logs and reports live
A packaged game keeps `logs/` and `crashes/` **beside** its save directory
(`%APPDATA%\<game>\logs`), never inside it, because a store's cloud sync (Steam Cloud) takes the
save directory whole. A loose run keeps them **inside** its save directory, which the cook and
git already leave alone.

### The hook records; the guard reports
`ackee_report::install` sets a panic hook that records each panic — message, location, thread,
and a backtrace captured unresolved, since resolving symbols is the slow part — counts it, and
chains to the hook that was there before. It writes nothing. The player's whole run goes through
`ackee_report::run_guarded`, and only a panic that unwinds out of it — which every fatal panic
does, the pool's and the render thread's included — writes a report, from the last record. A
caught panic is counted and listed (the last five) in the next report and is not a crash.

The hook does **not** run the shutdown systems. A panic can leave the world half-updated, and
the shutdown systems write saves; a save written from that world could be worse than the crash.

### What a report holds
`<crash dir>/<time>/report.json`, schema 1: the kind (`panic`, `native`, `device_lost`), the time
in UTC, the game's name and version, the engine's version, commit and ABI minor, the run (uptime,
frame, scene as a path in the assets, modules, caught panics), the machine (OS and version, CPU,
cores, memory), the GPU (adapter, backend, device type, driver, tier), the panic or the detail,
and the log's last 500 lines. The player's home directory is written as `~` wherever it appears,
because the log names the save directory and a home directory is usually named after its owner.
A lost GPU device writes a `device_lost` report when it is first noticed.

### Native crashes go through a monitor process
A native fault — an access violation, a stack overflow, an illegal instruction — is caught by
`crash-handler` (Embark Studios, MIT or Apache-2.0), and its minidump is written by a **monitor**:
the player started again with `--crash-monitor <socket> <crash dir>` (`minidumper`), since the
crashing process is the worst place to write it. The game keeps the monitor told what a report
needs over a local socket: the run's context on every change, the frame about once a second, the
panic counts; the monitor takes the log's last lines from the run's log file. The crash handler
owns a second connection and uses it for nothing but the exception code and the dump request, so
a fault while the first is in use cannot leave the handler waiting, and it allocates nothing.
Only windowed runs start a monitor. On Windows an `abort` goes through `__fastfail`, which no
handler sees; Rust panics unwind and are the hook's. `ackee package` keeps each build's PDBs and
binaries in `target/symbols/<game>/<time>/` for upload to the crash service.

### Reports are sent on the next start, as Sentry envelopes
With `[crash] dsn` and the player's consent, a background thread sends each report an earlier
run left as one envelope: an event built from the report (kind, message, release, OS, device,
GPU, tags for the scene, backend, tier and engine commit), with the report, the log, the
backtrace and the minidump (`event.minidump`, up to 64 MiB) attached. Accepted reports are
deleted; the first refusal stops sending until the next start; reports older than 30 days are
deleted unsent. Consent is the player setting `privacy.crash_reports` (1, 0 or unset), read when
the settings load and whenever gameplay saves them, so a game's own screens ask and the engine
needs no ABI for it; 29e's calls are a convenience over the same setting. Sends are serialized,
so a report is never posted twice.

### Telemetry is opt-in, queued, and sent on the next start
`[telemetry] endpoint` names the game's own HTTPS endpoint. With the player setting
`privacy.telemetry` at 1, and only in a player's windowed run (never a replay), the engine queues
three events in `telemetry/queue.jsonl` — a session's start (machine, GPU, versions), each scene
load (its path in the assets, the time), a session's end (length, frame time and fps at the 50th,
95th and 99th percentiles from a 0.1 ms histogram of wall-clock frame times, frames over 50 ms,
panics caught, devices lost) — each stamped with a random install id, a session id and the time.
The next start posts what earlier sessions queued as one batch and removes it on acceptance.
Withdrawing consent deletes the queue and the install id, so agreeing again starts a new one.
The frame histogram is measured by the wall clock, not the engine's `Time`, whose delta is
clamped and would hide the very hitches worth counting.

### Consent is two player settings, with a typed ABI and an engine prompt over them
`privacy.crash_reports` and `privacy.telemetry` (1, 0 or unset) are the whole of consent. ABI 1.21
adds `consent_get`, `consent_set` and `crash_reports_pending` as typed calls over the same two
settings, so a game's screens ask in their own style; `[privacy] prompt = "engine"`, the default,
has the engine ask on first launch in a windowed run, with a dialog drawn in the UI layer and
answered by mouse, keyboard or pad, one question at a time and only for what the game names a
destination for.

### The user's decisions (2026-10-03)
The **Sentry protocol** to an endpoint each game names, so sentry.io, a self-hosted Sentry and
GlitchTip all work and the engine names no vendor; reports never sent from the crashing process
and never without the player's consent. Telemetry (29d) is **opt-in**, asked separately from
crash reports.

## Consequences
- Every run that crashes leaves a report a player can attach to a bug report, before anything
  is sent anywhere.
- A module that panics every frame costs a backtrace capture per panic (unresolved, so cheap);
  it is counted, not reported.
- The scene appears in a report as its path in the assets, never as an absolute path.
- Panics the engine catches must stay caught by `catch_unwind`, not by the hook; the guard is
  what turns a panic into a report.

## Alternatives considered
- **Writing the report in the hook.** The hook runs before `catch_unwind`, so every panic a
  module raises at the ABI boundary would have become a crash report.
- **A thread-local "inside a catch" guard set around each `catch_unwind`.** Rust modules catch
  their own panics in the SDK, which links neither the engine nor its crates, so the guard could
  not be set there.
- **Logs and reports inside a packaged game's save directory.** Simpler, and synced to every
  machine the player owns.

## Addendum: build ids and symbol upload (Phase 69d, 2026-10-26)

`ackee package` stamps every package's `game.toml` with a `build_id` (`<game>-<time>`, or
`--build-id`); the player sets it in the report's context (`set_build`), so it reaches the
native monitor too, and the report writes it as `game.build` (a field added: schema 1 holds).
The Sentry event carries it as `dist` and a `build` tag. `ackee package --upload-symbols` sends
the build's PDBs with Sentry's chunked debug-file upload (chunk-upload settings, the missing
chunks by SHA-1 as a multipart form, *assemble* until the server has the file), to `[crash]
symbols_url`, `symbols_org` and `symbols_project` with `SENTRY_AUTH_TOKEN`. `symbols::Pdb` reads
a PDB's debug id and its procedures and publics, enough to name a frame. Tested against a
stand-in service (no real endpoint or credentials): the player's PDB goes up in chunks, a second
upload sends none, a wrong token is refused, and a native crash of a build stamped with a build
id carries it and symbolicates, through the minidump's module and debug id and the assembled
PDB, to `ackee_report::crash_test::crash_for_test` (marked `#[inline(never)]` so the fault is in
it).
