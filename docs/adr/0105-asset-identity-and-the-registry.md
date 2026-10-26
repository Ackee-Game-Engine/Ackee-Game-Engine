# ADR 0105: Asset identity and the registry

- **Status:** Accepted (Phase 73)
- **Date:** 2026-10-26

## Context

Assets are found by their path in the asset directory, written as a quoted string
(`"textures/brick.png"`) in scenes, prefabs, materials and every other RON file. The content
browser's rename (the level-editing pass) rewrites those strings on disk, but only in the RON,
TOML and JSON files under the asset root, outside the undo history, and not in a glTF's own
relative `uri`s; a file moved in Explorer or brought in from another branch breaks silently
until a cook or a run trips over it. Nothing knows what depends on what, so "what uses this
texture" is a text search, "what makes this level 900 MB" is a guess, and every cook re-cooks
every asset. Phase 73 adds the asset database studios expect from Unreal (redirectors, the
asset registry, the reference viewer and size map, the derived-data cache, data validation) and
Unity (stable GUIDs in `.meta` files), without changing a shipped game.

Three constraints shape it:

1. **Packs must not change.** Every sample's pack is held byte for byte, and the parity reports
   compare packaged runs with loose ones, so ids written into source files must never reach a
   cooked byte.
2. **Existing projects keep loading** with nothing written into them: thousands of files in the
   samples and in Fogbound carry no id today.
3. **The runtime loads by path.** Ids are a tool concept; the player, the server and the ABI
   do not change (no ABI step).

## Decision

### One tools crate, `ackee_assetdb`

The identity rules, the registry, redirects, the derived-data cache and the validation rules
live in a new pure-Rust crate used by the cook (`ackee_engine`), the editor core, the MCP
server and `ackee assets`. It reads files and never renders, so it keeps the wasm check.

### Ids: 128 bits, derived from the path until they are written

An `AssetId` is 128 bits, printed as 32 lowercase hex digits. An asset without a stored id has
the id **derived from its path**: the first 16 bytes of SHA-256 over `ackee-asset-id\0` and the
path as other assets write it. The same path gives the same id on every machine, so a project
that has never been touched by this phase already has stable ids, and nothing is written to
give it them. An id is **written** (and from then on kept) when it has to outlive the path:
before an asset is renamed or moved, when it is given tags or a licence, and by
`ackee assets assign-ids`, which writes every asset's.

Where it is written:

- **A RON asset keeps it in a header**: leading comment lines starting `//@`, which every RON
  parser skips. Together they are one RON value, `(id: "...", tags: [...], licence: "...",
  refs: {...})`.
- **Every other file keeps it in a side-car**, `<file>.meta.ron` (`brick.png.meta.ron`,
  `robot.gltf.meta.ron`), holding the same value as plain RON. Side-cars are written only when
  needed; a project is not doubled in files.

Considered: a field in each format (rejected: every parser and writer changes, and the field
would be cooked); a `.meta` beside every file as Unity does (rejected: written up front it
churns every project, and the derived id makes it unnecessary until a file moves); one central
id table (rejected: every rename conflicts in one file on merge).

### References carry the id beside the path

A reference stays the quoted path every loader reads. Its id goes into the referencing file's
header, `refs: {"textures/brick.png": "<id>"}`, written whenever the header is written (a
rename touching the file, `assign-ids`, the editor's saves that keep headers). A reference
without a recorded id is checked by path as before.

**The cook strips the header.** A RON file's leading `//@` lines are taken off before it is
checked and packed, so an id, tags, a licence or a reference table never reach a pack: a
project's packs are byte-identical before and after `assign-ids`, and every sample's pack is
byte-identical to the one cooked before this phase. `.meta.ron` side-cars and redirects are left
out of the pack, as `*.creator.ron` recipes are.

### Renames and moves leave redirects

Renaming or moving an asset (the content browser, `assets.*` over MCP, `ackee assets move`):

1. writes the asset's id where it is kept, if it was only derived, so it survives the move;
2. moves the asset with its side-cars (`.meta.ron`, `.texture.ron`, `.model.ron`, and anything
   else named `<file>.<suffix>`);
3. rewrites every reference: quoted paths in the RON, TOML and JSON files under the asset root,
   the `refs` tables, a glTF's relative `uri`s, and the open scene in memory;
4. leaves a **redirect** at the old path, `<old>.redirect.ron`: `(to: "<new path>", id: "...")`.

In the editor all of it is **one undo step** (a new `Edit::Rename` for each moved file, an
`Edit::File` for each rewritten file and each redirect, and the open scene's entity edits).

A redirect answers the references the rename could not reach: gameplay code that names a path
as a string, files outside the asset root, and files that arrive later from another branch.
The registry resolves a path through redirects (chains followed, cycles refused), and the cook
fails a RON reference that still names a redirected path with the file, the line and the new
path. `ackee assets fix-redirects` rewrites every remaining reference, the project's code
included, and deletes the redirects. The runtime does not follow redirects: a packaged game
loads what its pack holds, and the cook has already refused a stale reference.

A reference whose recorded id is found nowhere, at its path or elsewhere, **fails the cook**
naming the referencing file and line: `level.ron:14: "textures/brick.png" (id 4c0f...) is not
in the asset directory`. One whose id is now at another path names that path and the fix.

### The registry: an index rebuilt incrementally from disk

`Registry` holds one record per asset under the asset root: path, id (and whether it is stored
or derived), type, tags, licence, size on disk, content hash, modification time, the hard and
soft dependencies, and the cooked size and estimated video memory where known.

- **Dependencies** are read from the files themselves: every quoted string in a text asset that
  names a file in the asset directory, root-relative or relative to the file (which is how a
  glTF names its buffers and images), and a side-car's owner. They are **soft** from the assets
  that load on demand -- graphs, data tables, sequences, behaviour trees -- and **hard**
  otherwise.
- **Licence** is the header's or side-car's `licence`, else the `LICENSES.md` row that names
  the file (the first `LICENSES.md` above it, as `ackee import` looks).
- **Video memory** is estimated from the source (a texture's size and the format the cook
  gives its use, with the mip chain; a glTF's buffers) and replaced by what the cook measured
  after a cook.
- The index is kept in `<project>/.ackee/assets/registry.ron` (derived, never committed).
  `refresh` stats every file and re-reads only those whose size or modification time changed,
  or that are new or gone. The editor refreshes it from its file watcher (the poll that already
  watches import sources) and after its own file operations; the cook refreshes it before it
  cooks and writes the cooked sizes back. **An incremental refresh equals a full rebuild**, which
  is the registry's test.

Queries: `find` (words in the path, type, tag, licence), `references` (what an asset uses),
`dependents` (what uses it), the closure of either, `unused` (nothing reaches it from a scene,
the project's `[game]` files, `LICENSES.md` or the redirects' targets), and `size` (cooked
bytes and video memory over an asset's hard closure, which is the size map). MCP has
`assets.find`, `assets.references` and `assets.dependents`.

### The incremental cook: a derived-data cache keyed by what a cook reads

With `[cook] incremental` (on by default for `ackee cook` and `ackee package`) each source file's
cooked entries are stored in a derived-data cache under a key that is SHA-256 over:

- the cook's build: SHA-256 of the running executable, so any rebuild of the engine misses every
  entry and no entry made by other code is ever read, and a `COOK_CACHE_VERSION` constant for the
  cache's own entry format (machines running one build share entries through the shared cache);
- the file's name and the hash of its bytes with the header stripped;
- the settings: every `[cook]` option, and the texture usage, hull, virtual-geometry and atlas
  facts the cook derives from the scene for that file;
- **the device** for the GPU jobs: `cpu` when the tool device is `auto` or `cpu` (whose GPU
  paths give the CPU's bytes, Phase 57), and the adapter's name and backend when it is `gpu`;
- the hashes of everything the file reads: its hard and soft dependency closure, its side-cars,
  and the baked navigation, sky-exposure and atlas pages the cook built for it.

A hit is exactly the bytes the cook would have written, so a second cook of an unchanged project
re-cooks nothing and writes a byte-identical pack, and changing one texture misses that texture
and the assets whose closure holds it -- its dependents -- and nothing else. The cache is a
directory of files named by key, written to a temporary name and renamed into place, local under
`target/ackee-cook-cache/ddc`, with an optional **shared** directory (`[cook] shared_cache`,
which may be a network path) read after the local one misses and written after a cook. Errors
are never cached. The cook report counts hits and misses.

### Validation rules, in the cook and on save

Rules per asset type, from `[assets]` in `ackee.toml`: a texture's size limit (per folder group
until Phase 75c's texture groups exist), models above a triangle count without levels of detail
(virtual geometry exempt), an empty licence on an asset that came from the Library tab, and
naming rules per type (`texture = "t_*"`, lower case, no spaces). Each finding names the asset,
the rule and the fix. The cook reports them as warnings, or fails on them with
`[assets] validation_errors = true`; the editor runs them when an asset is saved or changes on
disk and lists them in the Problems panel with a link to the asset.

## As built (2026-10-26)

- The crate is `crates/ackee_assetdb` (`id`, `meta`, `refs`, `facts`, `registry`, `ops`, `ddc`,
  `validate`), re-exported as `ackee_engine::assetdb`. Renames are planned (`ops::plan_move`)
  before anything is touched; the editor turns a plan into one undo step with a new
  `Edit::Rename` per moved file beside `Edit::File`s, and `ackee assets move` applies it.
- The editor keeps headers through every edit it records (`Edit::keeping_headers`, applied in
  `perform`, `perform_batch` and `apply_step`, and in the scene's save), so a form that writes
  a whole RON file does not lose the file's id.
- The registry is refreshed by the editor's file watcher (a stat walk at most every two seconds,
  the poll the import sources already had) and before any answer after the editor itself wrote
  files; the cook refreshes it from the project's index and writes back what each asset cooked
  to (bytes and video memory) for the size map.
- Dependencies are found by quoted strings, so a cook step that reads a file by a name it builds
  rather than one written in a source file must put it in the key: the terrain's tiles
  (`<manifest stem>_tiles/`) and a sound's `.stream` marker are, and the sky-exposure maps,
  navigation and atlas pages are keyed by their bytes.

## Consequences

- No pack, report, frame or hash changes, and no ABI step: ids exist only in source files and
  tools.
- A project gains files only where it asks for them: `.meta.ron` side-cars for binary assets
  that moved or were tagged, `.redirect.ron` files until `fix-redirects`, and headers on RON
  files that were renamed, tagged or touched by `assign-ids`.
- A RON file rewritten by a tool that does not keep headers loses its stored id and falls back
  to its derived one; the registry's index still has the old id and the editor's writers keep
  headers, but third-party scripts that rewrite RON should keep the leading `//@` lines.
- The cook cache is only as good as its key. Anything a cook step reads must be a dependency
  the registry finds or part of the key; a cook step that starts reading a file by a name it
  builds rather than one written in a source file must add it to the key, which
  `COOK_CACHE_VERSION`'s comment says.
