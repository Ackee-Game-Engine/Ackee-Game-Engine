# ADR 0048: The libraries are opt-in and credited, and the live link is a protocol, not a library

- **Status:** Accepted
- **Date:** 2026-09-23

## Context
[ADR 0047](0047-import-pipeline-and-source-assets.md) is how a file becomes an asset. This record
is two ways files arrive without anyone saving them first: from a free library on the internet,
and from Blender while an artist is still working.

Both reach outside the engine, and each drags a question the import pipeline did not have to
answer.

**The libraries** are Poly Haven and ambientCG, whose models, textures and skies are all CC0. The
assets need no credit. The services have terms of their own, separate from the assets' licence:
Poly Haven's API terms (read 2026-09-23) ask that software built on the live API send a
User-Agent naming itself and make it visible to users that the content comes from Poly Haven;
ambientCG publishes no API terms beyond asking for reasonable use, and says plainly its API is
one person's work. An editor that searches them talks to the internet, which the engine has never
done, and an assistant driving the editor through the MCP server could then do it too.

**The live link** means sending a model from Blender to a running editor. The Blender add-on in
`tools/blender/` is GPL-3.0-or-later, because an add-on that imports `bpy` is GPL when it is
distributed; the engine is not. [ADR 0044](0044-faces-capture-and-the-character-creator.md)
already drew that line for the character side-cars: the two talk only through files specified in
the book. A socket has to hold the same line.

## Decision

### The network is off until someone turns it on
The Library tab does nothing until the **Online asset library** preference is on; before then it
explains what it would do and offers the switch. Nothing in the engine, the editor or the tests
touches the network before that: every request goes through a `Fetch` trait, the editor's is
`ureq` over rustls, and every test's is either a recording or a fetcher that refuses all URLs.

The MCP server has a seventh permission, `network`, which is **not in the default set**. The
library tools need it as well as `read` or `edit`, so an assistant can search or download only
when the person running the server said it may, in `[mcp] allow` or `--allow`.

### Credit where the terms ask, a licence line where the rule asks
Every request carries `AckeeEngineEditor/<version> (+<repository>)` as its User-Agent. The tab
names each source on its toggle and every result tile names where it came from, which is the
visible credit Poly Haven asks for. Every download that becomes an asset appends its `LICENSES.md`
line — name, authors, the source, the page, `CC0-1.0` — because the engine's rule is that every
shipped asset is credited, whatever its licence requires.

### Downloads are checked, cached per user, and cannot write outside the cache
Poly Haven lists an MD5 for every file and each download is checked against it; ambientCG ships
zips, and every entry's path is checked part by part so a response cannot write outside the
cache. Downloads are cached per user, not per project, so two projects share one and none commits
it. A download is imported through the same pipeline as a dropped file, as one undo step that also
takes back the licence line, the placed model or the new sky.

### The live link is a documented protocol
[Live link protocol](../book/src/reference/live-link.md) is the whole of it: a frame (`ACKL`, a
length, a JSON header, the files) over a TCP socket on `127.0.0.1`, authenticated with a token the
editor writes into `<project>/.ackee/livelink.json` while it listens and removes after — the same
way `.ackee/mcp.json` works for the MCP bridge. The add-on was written from the page, and the
editor's side was written from the page, by different hands, so no code crosses from the GPL side
to the other; the add-on's tests run it against a fake editor, and the editor's against a client
that lays out the bytes from the spec.

### The editor does network I/O off its thread and imports on it
The listener thread gives each connection its own thread, which reads the request with limits
(64 KiB of header, 1 GiB of files, thirty seconds between bytes) and checks the version, token,
name, folder and every path before anything is written. What passes is queued, and the editor
thread imports it between frames, so an import never sees a half-drawn frame and a slow client
never stalls the window. The first send of a name imports and places the model; later sends
reimport it with the settings its `.model.ron` holds at the time, so a setting changed in the
editor survives the next send from Blender, and the entity stays where it was put.

## Consequences
- An indie developer gets CC0 models, textures and skies inside the editor, credited, in a click;
  a studio that does not want its editor on the internet never turns the preference on.
- An assistant cannot reach the internet by accident.
- Blender round trips are seconds, not an export dialog and a drag, and the licence line between
  the add-on and the engine holds.
- The library tab depends on two free services that may change or go away; the recordings the
  tests use will not notice, so a broken API is found by a person, not by CI.

## Not done
- **Download progress** is a spinner, not a percentage: `Fetch` has no progress callback.
- **Sketchfab and Fab** sign-in, which would bring accounts and licences that differ per item, are
  on the stretch list.
- **Sockets of a static model** are listed in the inspector, not attachable: the `Socket` component
  rides a skeleton's joint.

## Alternatives considered
- **Bundling a curated CC0 pack** instead of searching: smaller surface, but thousands of assets
  would either bloat the repository or go stale; the services are the source of truth.
- **A Blender add-on that links the engine** (a Python extension module): fastest, and it would
  make the engine's code part of a GPL work. The socket costs a few milliseconds and keeps the line.
- **Watching an export folder** for the live link: no protocol at all, but no answer either — the
  add-on could not tell the artist that an import failed, or why.
