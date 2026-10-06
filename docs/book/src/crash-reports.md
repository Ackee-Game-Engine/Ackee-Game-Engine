# Logs and crash reports

Every game the player runs keeps a log, and a game that crashes leaves a report behind
([ADR 0074](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0074-crash-reports-and-telemetry.md)).
Nothing here is sent anywhere yet; a player can attach the files to a bug report.

## Where they are

| Run | Logs | Crash reports |
|---|---|---|
| A packaged game | `%APPDATA%\<game>\logs\` | `%APPDATA%\<game>\crashes\` |
| A loose run (`ackee run`) | `<save directory>\logs\` | `<save directory>\crashes\` |

A packaged game keeps them beside its save directory rather than in it, because Steam Cloud and
its like sync the save directory whole. On Linux `%APPDATA%` is `$XDG_DATA_HOME` (or
`~/.local/share`).

## Logs
A windowed run writes its log to `<start time, UTC>.log` as well as to the console, and the ten
newest files are kept. Screenshot, capture and simulation runs (`--screenshot`, `--capture`,
`--simulate`) write no file. What is logged follows `ACKEE_LOG` (see the
[command-line reference](reference/cli.md#environment-variables)).

## Crash reports
A panic that ends the game, or a GPU device lost to a driver reset, writes
`crashes/<time, UTC>/report.json` and the player exits with a failing code, saying where the report
is. A panic that the engine catches — a module's, at the boundary between the engine and gameplay
code — is not a crash: the next report counts it and lists the last five.

A report holds:

| Field | What it says |
|---|---|
| `kind` | `panic`, `native` (a native fault, later in Phase 29) or `device_lost` |
| `time` | When, in UTC |
| `game` | The game's name and version |
| `engine` | The engine's version, the commit it was built from and the scripting ABI's minor version |
| `run` | Seconds since start, the frame, the scene (as a path inside the game's assets), the modules loaded, and the panics caught before this one |
| `system` | The operating system and its version, the CPU, the number of logical cores and the memory |
| `gpu` | The GPU, the backend, the driver and the renderer's tier |
| `panic` | The message, where in the code it was raised, the thread and a backtrace |
| `detail` | Anything else known: a lost device's reason |
| `log_tail` | The log's last 500 lines |

The player's home directory is written as `~` wherever it appears, since the log names the save
directory and a home directory usually carries its owner's name. Backtraces name the engine's own
source files, as they were on the machine that built it.

The engine does not run the game's shutdown systems after a panic: they write saves, and a save
written from a half-updated world could be worse than the crash.
