# Logs, crash reports and telemetry

Every game the player runs keeps a log, and a game that crashes leaves a report behind
([ADR 0074](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0074-crash-reports-and-telemetry.md)).
A game with a crash service sends the reports there, on the next start and only with the
player's consent; without one, a player can attach the files to a bug report.

## Where they are

| Run | Logs | Crash reports |
|---|---|---|
| A packaged game | `%APPDATA%\<game>\logs\` | `%APPDATA%\<game>\crashes\` |
| A loose run (`ackee run`) | `<save directory>\logs\` | `<save directory>\crashes\` |

A packaged game keeps them beside its save directory rather than in it, because Steam Cloud and
its like sync the save directory whole. On macOS `%APPDATA%` is `~/Library/Application
Support`, and on Linux `$XDG_DATA_HOME` (or `~/.local/share`).

## Logs
A windowed run writes its log to `<start time, UTC>.log` as well as to the console, and the ten
newest files are kept. Screenshot, capture and simulation runs (`--screenshot`, `--capture`,
`--simulate`) write no file. What is logged follows `ACKEE_LOG` (see the
[command-line reference](reference/cli.md#environment-variables)).

## Crash reports
A panic that ends the game, or a GPU device lost to a driver reset, writes
`crashes/<time, UTC>/report.json` and the player exits with a failing code, saying where the report
is. A **native crash** — an access violation, a stack overflow, an illegal instruction, often in
a driver — writes `minidump.dmp` beside the report: a windowed run starts a second copy of the
player as a crash monitor, which the game keeps told what a report needs, and which writes both
from outside when the game faults (a faulted process is the worst place to write anything). The
monitor exits with the game. A panic that the engine catches — a module's, at the boundary between the engine and gameplay
code — is not a crash: the next report counts it and lists the last five.

A report holds:

| Field | What it says |
|---|---|
| `kind` | `panic`, `native` or `device_lost` |
| `time` | When, in UTC |
| `game` | The game's name and version |
| `engine` | The engine's version, the commit it was built from and the scripting ABI's minor version |
| `run` | Seconds since start, the frame, the scene (as a path inside the game's assets), the modules loaded, and the panics caught before this one |
| `system` | The operating system and its version, the CPU, the number of logical cores and the memory |
| `gpu` | The GPU, the backend, the driver and the renderer's tier |
| `panic` | The message, where in the code it was raised, the thread and a backtrace |
| `detail` | Anything else known: a native crash's exception (`exception 0xC0000005 (access violation)`), a lost device's reason |
| `log_tail` | The log's last 500 lines |

The player's home directory is written as `~` wherever it appears, since the log names the save
directory and a home directory usually carries its owner's name. Backtraces name the engine's own
source files, as they were on the machine that built it.

`ackee_player --crash-test panic` (or `native`, or `stack-overflow`) crashes on purpose as soon
as the reporter is set up, to check the whole path on a player's machine.

An `abort` — a panic during a panic, `std::process::abort` — ends a process on Windows in a way no
handler sees, so it leaves no report; the engine's panics unwind and are reported.

## Sending reports
Name a Sentry DSN in the project's [`[crash]`](reference/project-files.md#crash) section — from
sentry.io (it has a free tier), a self-hosted Sentry, or GlitchTip — and `ackee package` copies it
into `game.toml`. Then, on each start, once the player has agreed, a background thread sends the
reports earlier runs left: each as one Sentry envelope holding an event (what Sentry groups and
shows: the kind, the message, the game's release, the OS, CPU, memory and GPU, the scene and the
engine's commit) with the report, the log, the backtrace and the minidump attached. A report the
service accepts is deleted; one it refuses waits for the next start; one more than 30 days old is
deleted unsent. Nothing is sent from the run that crashed, and a minidump larger than 64 MiB stays
behind while its report goes. GlitchTip takes the events and attachments but does not read
minidumps.

**Consent** is the player setting `privacy.crash_reports`: 1 agreed, 0 refused, not set not asked.
Nothing is sent until it is 1, and a refusal keeps the reports on the player's disk. See
[Asking for consent](#asking-for-consent).

## Telemetry
With the player's agreement, and only then, a game can learn how it runs on players' machines.
Name an HTTPS endpoint in the project's [`[telemetry]`](reference/project-files.md#telemetry)
section; the endpoint is the game's own (a small web service, a data pipeline) and takes POSTed
JSON. **Consent** is the player setting `privacy.telemetry` (1, 0 or not set), asked separately
from crash reports. Until it is 1 nothing is recorded at all; withdrawing it deletes what is
queued and the install id. Telemetry is collected only by a player's windowed run, never by a
headless, parity, replay or test run.

Events are queued in `telemetry/queue.jsonl` beside the logs and sent, as one batch, on the next
start: `{"schema": 1, "events": [...]}`. Every event carries `install_id` (32 random hexadecimal
digits, made the first time and kept in `telemetry/install_id`), `session_id` (random, per run)
and `time` (UTC), and one of:

| `event` | Fields |
|---|---|
| `session_start` | `game` (name, version), `engine` (version, commit, ABI minor), `system` (OS and version, architecture, CPU, logical cores, memory in MiB), `gpu` (adapter, backend, device type, driver, tier) |
| `scene_load` | `scene` (its path in the game's assets; a loaded save is `(a saved game)`), `load_ms` |
| `session_end` | `duration_secs`, `frames`, `frame_time_ms` and `fps` at the 50th, 95th and 99th percentiles, `hitches_over_50ms`, `module_panics`, `device_losses` |

Nothing else is recorded: no names, no paths outside the game's assets, no input, nothing from
the game's own state. The simulation never reads any of it.

## Asking for consent
Each of crash reports and telemetry is asked for separately, and only where the game names
somewhere to send it. Two ways:

- **The engine asks** (the default, `[privacy] prompt = "engine"`). On a player's first launch,
  in a windowed run, a dialog over the game asks "Send crash reports?" and then "Share anonymous
  statistics?", each with what is sent and a reminder that the answer can be changed in the
  options. It is answered with the mouse, the arrows and Enter (or Y and N), or a pad (left and
  right, A and B), and asked once.
- **The game asks** (`[privacy] prompt = "game"`), in its own first-launch screen and options,
  through the consent calls (ABI 1.21): `ctx.consent(Sharing::CrashReports)`,
  `ctx.set_consent(Sharing::Telemetry, true)`, and `ctx.crash_reports_pending()` for a screen that
  says the game closed unexpectedly last time. Both SDKs have them; see the
  [gameplay API](gameplay-api.md).

Either way the answers are the player settings `privacy.crash_reports` and `privacy.telemetry`, so
an options screen that writes them by name works too.

## What to tell players
A game that names a DSN or an endpoint should say so in its privacy policy and on its store page:
what is sent (the tables above), where (the service the game names), that each is asked for
separately and can be refused or withdrawn in the options, and that refusing keeps crash reports
on the player's own disk. This is not legal advice; a game sold in the EU should have its policy
read by someone who gives it.

## Debug symbols
A minidump names code by address. `ackee package` keeps each build's debug symbols (`.pdb`) and
binaries in `target/symbols/<game>/<time>/` in the project, not in the package. Upload them to
the crash service so its stack traces have names: `ackee package --upload-symbols` does it with
Sentry's chunked debug-file upload, which sentry.io, a self-hosted Sentry and GlitchTip take,
to the service `ackee.toml` names, with the token in `SENTRY_AUTH_TOKEN` (never in a file):

```toml
[crash]
dsn = "https://<key>@o42.ingest.sentry.io/7"
symbols_url = "https://sentry.io"
symbols_org = "my-studio"
symbols_project = "my-game"
```

Keep them for as long as that build is played: a later build's symbols do not match.

On macOS there are no PDBs. A release build keeps its symbol table, and a minidump names each
Mac module by its Mach-O UUID, so `ackee package` keeps the player and the module themselves,
and `--upload-symbols` sends those, named by their UUIDs. A crash's report names the Mach
exception (`Mach exception 1 (EXC_BAD_ACCESS)`) where Windows names its exception code and Linux
its signal.

**The build id.** Every package's `game.toml` is stamped with a `build_id` (`<game>-<time>`, or
`--build-id`), which every crash report carries (`game.build`) and which Sentry shows as the
event's *dist* and a `build` tag; `ackee package --steam` writes it into the Steam build's
description too, so a crash names the Steam build it came from and the symbols uploaded with it.
`ackee_player --build-id` sets it for a loose run.

The engine does not run the game's shutdown systems after a panic: they write saves, and a save
written from a half-updated world could be worse than the crash.
