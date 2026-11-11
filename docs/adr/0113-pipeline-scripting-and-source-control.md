# ADR 0113: Pipeline scripting and source control

- **Status:** Accepted (Phase 84)
- **Date:** 2026-10-27
- **Numbering:** 0107–0112 belong to the Phase 68g agents built beside this one.

## Context

Studios automate content with scripts and keep it under version control, with locks on
binary files that cannot be merged. Unreal embeds Python in the editor and ships source
control providers for Git, Perforce and Plastic. Ackee had three pieces of this and none of
the rest:

- **MCP** (Phase 14): every editing operation as a tool with a schema, permission tiers
  (`[mcp] allow`) and the editor's undo, over stdio (`ackee mcp`) or a running editor's
  localhost socket (`ackee edit --mcp`, `ackee mcp --attach`).
- **Editor extensions** (47e, ADR 0085): native libraries that add panels, inspectors,
  gizmos and menu items through a C table of their own.
- **The asset database** (73, ADR 0105): a registry of every asset, searches, moves with
  redirects and bulk edits as one undo step.

There was no library a pipeline programmer could script against, no way to make many calls
undo as one, no batch rename, resize or reimport, and no source control in the editor.

## Decision

### Python drives the editor over MCP; no interpreter goes inside the engine

The `ackee` Python package (`tools/python/ackee`, standard library only, Python 3.9+) is an
MCP client. `ackee.headless(project)` starts `ackee mcp --stdio` for a batch script with no
window; `ackee.connect(project)` attaches to the editor a person has open, through the token
file the editor writes (`.ackee/mcp.json`). A script therefore gets what an assistant gets:
the same tools, the same permission tiers (the server's `[mcp] allow`, or `allow=` for a
headless one) and the same undo history as a person's edits. A refusal for a missing
permission is its own exception (`ackee.PermissionDenied`).

Embedding CPython was rejected: it would add a native dependency, a second scripting ABI and a
GIL to an editor whose core is single-threaded and not `Send`, and it would give scripts a
way around the permission tiers. Over MCP, a script is a separate process that can crash or
hang without taking the editor with it, and the same script runs against a window or a
headless server unchanged.

### The wrappers are generated from the description table

`ackee_mcp::python` writes `tools/python/ackee/_tools.py` from the same `ToolDesc` tables that
make the JSON Schema clients see and the book's reference: one class an area, one method a
tool, required arguments positional, optional ones keyword-only and sent only when given
(`UNSET`, since `null` means something to some tools), Python's reserved words given a `_`
(`assets.import_`). `cargo run -p ackee_mcp --example mcp_python` regenerates it and
`tests/python_bindings.rs` fails when the file is stale, so the wrappers cannot drift from
the server.

### A script undoes in one step

`history.begin_group` seals the last undo step and remembers the history's next id;
`history.end_group` joins every step whose id is at least that into one
(`History::combine_last`), named by the script. In Python it is `with editor.undo_group(...)`,
which also ends the group when the block raises, so a half-finished script is still one
step. Steps undone inside the group are not in it. One group is open at a time.

### Batch actions are the editor core's, called three ways

`ackee_editor_core::pipeline` holds rename by rule (find and replace, case, prefix and
suffix, a number in path order; only the name changes, the folder and everything from the
first `.` stay), resize (each texture's `max_size` in its `.texture.ron`, absolute or a
fraction of the source rounded down to a power of two; the source image is never touched)
and reimport (each imported model from its recorded source). Each works on a selection
(paths, or a 73c registry search), is one undo step, and can run dry. A rename rule is
checked before anything moves: no empty or unusable name, no two assets given one name, no
name another file already has. The MCP tools `batch.rename`, `batch.resize` and
`batch.reimport`, the Python wrappers and the editor's Pipeline panel are all these
functions.

### Source control is the command line

`ackee_editor_core::source_control` runs `git` and `p4` as a person would and reads their
machine-readable output: `git status --porcelain=v1 -z`, `git ls-files -z`,
`git check-attr lockable`, `git lfs lock|unlock|locks --json`, and `p4 -ztag info|fstat|
edit|add|lock|unlock`. No library is linked, so credentials, hooks, LFS and P4CONFIG work
as they do in the team's own tools. Which program runs is `[source_control]` in
`ackee.toml` (`provider = "auto"` finds `.git` or a P4CONFIG file; `git` and `p4` name the
programs), which is also how a test puts a fake in its place.

- **Status** for the content browser is read on a worker thread every three seconds for the
  folder shown, so the window never waits for `git status`; each tile gets a badge.
- **Locks**: Git LFS's `lockable` attribute and Perforce's `+l` file type mark the files that
  take one. Local status shows the workspace's own locks (`git lfs locks --local`, fstat's
  `ourLock`/`otherLock`) without asking the server; `vcs.locks` asks it.
- **Checking out on edit** happens before the editor writes a file (an `Edit::File`, a
  rename's source, a scene save), and only when `checkout_on_edit = true`: a lock reaches
  the team's server, which a project must choose. A file someone else holds stops the write,
  naming them. A new Perforce file is marked for add after it is written.

## Consequences

- Scripts need no build step and no install: the package is one folder. They are as capable
  as the MCP tools, and no more.
- Every new MCP tool appears in Python by regenerating one file; CI catches a stale one.
- The editor gains no dependency. A team without Git LFS or Perforce sees nothing change.
- **Not built:** utility panels through 47e's extensions need the editor-extension table to
  call batch actions or tools (`run_action`, below); until then the Pipeline panel is the
  editor's own and extensions draw panels as before. A Perforce rename is a write of the new
  file and a delete of the old one, not `p4 move`. Status is per folder shown; there is no
  history view, diff or submit: commits and submits stay in the team's own tools.
- **Editor extension need** (for the single ABI step): `int32_t (*run_action)(AckeeEditorHost*,
  const char* action, const char* args_json, char* out, uint32_t out_len)` appended to
  `AckeeEditorApi` (its `size` grows, the version stays 1), running `batch.rename`,
  `batch.resize`, `batch.reimport`, `vcs.status` and `vcs.checkout` on the editor the
  extension is loaded in and writing the JSON result. *(2026-11-07: built as written, with
  `history.begin_group` and `history.end_group` too, [ADR 0125](0125-abi-1-51.md); a buffer too small returns minus
  the size needed and a call with a null action writes the last result again, so a retry never
  runs an action twice. Utility panels through 47e's extensions call the batch actions.)*
