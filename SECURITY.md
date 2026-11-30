# Security

## Reporting a problem

**Do not open a public issue for a security problem.** Report it privately through GitHub:
[Report a vulnerability](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/security/advisories/new)
(the repository's *Security* tab). Only the maintainers can read the report.

Say what is affected, how to reproduce it (a file, a packet capture or a replay helps most),
and which version or commit you saw it on (`ackee --version`).

You should have an answer within a week. We will confirm the problem, tell you what we plan to
do and when, and credit you in the release notes unless you would rather we did not. Please
give us the chance to release a fix before you publish.

## What counts

Ackee runs data and network traffic that the person running it did not write. A way to make it
do something its author did not intend is a security problem, in particular:

- **The network:** anything a peer's bytes can do to a server or client beyond the game's own
  rules — crashes, memory or CPU exhaustion, reading or writing out of bounds, getting past
  the handshake or the strike limits (`ackee_net`, `ackee_engine::netplay`, the relay).
- **Files a game loads from elsewhere:** content packs, scenes, saves, replays, graphs, mods
  and imported assets that crash the engine, corrupt memory or reach outside their directory.
- **The MCP server and the editor's API** (`ackee_mcp`, `ackee_editor_api`): doing more than
  the permissions it was started with allow.
- **Crash reports and telemetry:** sending anything that was not opted into.
- **The release process:** anything that would let someone else's code into a published build.

A gameplay module is native code that the game's author chose to load, and is trusted: that a
module can crash the game it is part of is not a security problem.

## Supported versions

Fixes go to `main`, so into the next nightly, and to the newest stable release as a patch
version ([docs/RELEASING.md](docs/RELEASING.md)). Older stable releases are not patched.
