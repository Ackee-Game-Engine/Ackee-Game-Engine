# Pipeline scripting and source control

Content teams automate the editor with scripts and keep their assets under version control.
Ackee does both from outside the engine: scripts are Python programs that talk to the editor
over [MCP](assistants.md), and source control is Git (with LFS) or Perforce, run through
their own command lines. See [ADR 0113](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0113-pipeline-scripting-and-source-control.md)
for why.

## Python scripts

The `ackee` package is in `tools/python/ackee`. It uses only the standard library (Python 3.9
or newer), so there is nothing to install: put `tools/python` on `sys.path`, or copy the
`ackee` folder beside a script.

```python
import sys
sys.path.insert(0, "path/to/ackee-engine/tools/python")
import ackee

# No window: `ackee mcp --stdio` on the project, allowed to read and edit.
with ackee.headless("my_game", allow="read,edit") as editor:
    with editor.undo_group("Tidy the crates"):
        crates = sorted(editor.scene.find("Crate")["rows"], key=lambda r: r["label"])
        for index, row in enumerate(crates):
            editor.scene.rename(row["id"], f"crate_{index + 1:02}")
            editor.scene.set_transform(row["id"], position=[2.0 * index, 0.5, 8.0])
    editor.scene.save()
```

- `ackee.headless(project, allow=..., scene=..., modules=...)` starts the `ackee` program
  (found through `exe=`, `$ACKEE_EXE` or the path) as a headless server for a batch script.
- `ackee.connect(project)` attaches to the editor open on the project. Start it with
  `ackee edit --mcp`; the editor writes where it listens and a token into `.ackee/mcp.json`.
  The script's edits appear in the window and in its History panel.

Every MCP tool is a method, by area: `editor.scene.rename(...)`, `editor.assets.find(...)`,
`editor.batch.resize(...)`, `editor.vcs.status()`. Required arguments are positional and
optional ones are keywords. The methods are generated from the server's own tool tables, so
their arguments and documentation are exactly the [MCP tools reference](reference/mcp-tools.md);
`editor.call("scene.rename", {...})` calls a tool by name. A tool that fails raises
`ackee.ToolError`; one the server was not allowed raises `ackee.PermissionDenied`.

**Permissions** are the server's: `[mcp] allow` in `ackee.toml` for the editor, or `allow=`
for a headless server. A script given only `read` can look but not change anything.

**Undo:** inside `with editor.undo_group("Label"):` every edit, scene or asset, joins one undo
step called `Label`, so a person takes the whole script back with one Ctrl+Z. The group ends
when the block raises too. Without it, each call is its own step.

Examples are in `tools/python/examples`: `tidy_crates.py`, and `batch.py`, which runs the
batch actions below from the command line.

> When the tools change, regenerate the wrappers with
> `cargo run -p ackee_mcp --example mcp_python`. A test fails while they are stale.

## Batch actions

Three actions work across many assets at once, each as one undo step, each with a dry run
that says what it would do. They are in the editor's **Pipeline** panel (Window ▸ Pipeline),
as the MCP tools `batch.rename`, `batch.resize` and `batch.reimport`, and as
`editor.batch.*` in Python. Assets are chosen by path, or by a search with the asset
database's words, types, tags and folder (in the panel: the content browser's ctrl-click
selection, or a search).

- **Rename by rule**: find and replace, then case (`lower`, `upper`, `snake`), then a prefix
  and a suffix, then a number in path order. Only the name changes: the folder stays, and
  so does everything from the first `.` (`gold.material.ron` keeps `.material.ron`). Every
  reference is rewritten and a redirect left, as a single rename does. A rule that would give
  two assets one name, or a name another file has, is refused before anything moves.
- **Resize textures**: sets each texture's largest cooked size (`max_size` in its
  `.texture.ron`), in pixels or as a fraction of the source rounded down to a power of two,
  and optionally its Downlevel size. The source image is not changed.
- **Reimport models**: imports each model again from the source its settings file records.

```sh
python -I tools/python/examples/batch.py my_game rename --types Texture --prefix T_ --dry-run
python -I tools/python/examples/batch.py my_game resize --folder textures/props --max-size 1024
python -I tools/python/examples/batch.py my_game --live reimport --folder models
```

## Source control

The editor finds Git or Perforce by itself and shows what it says about each file in the
content browser: a badge on the tile (`M` modified, `A` added, `D` deleted, `R` renamed,
`?` untracked, `U` conflicted, `E` opened for edit, `↓` out of date, `L` locked, green when
the lock is yours), with the details on hover. Status is read in the background every few
seconds for the folder shown.

Right-click an asset ▸ **Source Control** to **Check Out**, **Lock** or **Unlock** it. Over
MCP, in Python and from an editor extension's `run_action` these are `vcs.status` (a page at
a time with `offset` and `limit`), `vcs.locks`, `vcs.lock`, `vcs.unlock` and `vcs.checkout`.

### The Source Control tab

**Window ▸ Source Control** (or **Open Source Control** in the Pipeline panel) lists every
file Git or Perforce names under the asset folder, a page at a time (25 to 200 a page):

- **Show** what is **Changed** (anything not unchanged, or locked), **Locked**, **Lockable**,
  or **Everything**, and filter by path.
- Each row has its badge, its path, who holds its lock (green when it is you) and the buttons
  that apply: **Lock** for a lockable file, **Unlock** for one you hold, **Check Out** on
  Perforce. Tick rows (or a whole page) to **Lock**, **Unlock** or **Check Out** them together.
- **Team Locks ▸ Ask the Server** lists every lock the server holds (`git lfs locks --verify`,
  or Perforce's `ourLock` and `otherLock`), a page at a time, with **Unlock** for yours and
  **Break Lock** for someone else's, which asks again before it takes the lock away (Git LFS
  `--force`; Perforce needs an admin). The server is asked only when you press the button.

Status, the server's locks and every lock, unlock and check-out run in the background, so the
editor never waits for `git` or `p4`; a notice says what came of each. The tab keeps its own
status of the whole asset folder, apart from the content browser's.

- **Git with LFS:** files marked `lockable` (`git lfs track --lockable "*.png"`) take a lock
  through `git lfs lock`. Git LFS makes them read-only until then.
- **Perforce:** through the `p4` command line, with the workspace from your P4CONFIG or
  P4CLIENT as for any other tool. Exclusive (`+l`) files are lockable; checking a file out
  is `p4 edit`, and a new file is marked for add.

### Checking out on edit

With checking out on edit on, the editor readies a file before it writes it (a saved scene,
an asset setting, a renamed file): it locks a lockable Git LFS file, or opens a Perforce file
for edit. If someone else holds the lock, the write is refused and the message names them.
It is off unless the project turns it on, since a lock reaches the team's server:

```toml
[source_control]
provider = "auto"         # or "git", "perforce", "none"
checkout_on_edit = true
# git = "C:/Program Files/Git/cmd/git.exe"   # when not the one on the path
# p4 = "p4"
```

The Source Control tab's **Check out on edit** box changes it for the session.

Committing, submitting, diffs and history stay in your own tools; the editor shows status
and takes locks.
