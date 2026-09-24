# Live link protocol

The live link lets a tool running beside the editor — the Blender add-on in `tools/blender/`,
or anything else that can open a socket — send a model to a running editor, which imports it
and shows it in the scene at once. This page is the whole protocol: the add-on is written from
it, and so is the editor's side, which is how the two share no code and the add-on's GPL stays
on its side of the line.

## Finding the editor

An editor with the live link on (**Edit > Preferences > Live link**, or `ackee edit --live-link`)
listens on a port on `127.0.0.1` and writes where to find it into
`<project>/.ackee/livelink.json`, rewritten every time it starts and removed when it stops:

```json
{
  "version": 1,
  "port": 51234,
  "token": "4f9c0e7a1b2d3c4e5f60718293a4b5c6",
  "pid": 12345,
  "project": "D:/games/my_game"
}
```

The file is git-ignored, like `.ackee/mcp.json`. It is the only way to learn the token, and
the socket only listens on the loopback interface, so a client has to be on the same machine
and able to read the project to send anything.

## A request

One request per connection. The client connects, sends:

| Bytes | |
|---|---|
| 4 | `ACKL` |
| 4 | the header's length in bytes, little-endian `u32`, at most 65,536 |
| n | the header, UTF-8 JSON |
| … | the files' bytes, one after another, in the order the header lists them |

The header:

```json
{
  "version": 1,
  "token": "4f9c0e7a1b2d3c4e5f60718293a4b5c6",
  "name": "Crate",
  "folder": "models/blender",
  "place": true,
  "files": [
    { "path": "Crate.glb", "size": 48212 },
    { "path": "Crate.glb.hair.ron", "size": 1210 }
  ]
}
```

- `version` is 1. An editor refuses a version it does not know, and its error names the
  version it was sent.
- `token` must be the file's token.
- `name` is the model's name in the project: letters, digits, `_`, `-`, `.` and spaces, not
  beginning or ending with a space, and not made only of dots (`.` and `..` would name
  folders rather than a model).
- `folder` is where under the asset directory it goes, with forward slashes; the default, when
  it is missing or empty, is `live_link`. A slash at either end is dropped. It must stay inside
  the asset directory: no part of it may be empty, `.` or `..`, and it may hold no `:` or
  backslash.
- `place` asks the editor to put the model in front of the camera the first time it arrives;
  it is false when missing. Later sends of the same name update the model where it already is.
- `files` are relative paths with forward slashes, each listed once, no part of them empty,
  `.` or `..`, and no `:` or backslash in them; the first is the model, a `.glb`, and the rest
  are side-car files that belong beside it. Together they are at most 1 GiB.

## What the editor does

It keeps what arrived under `<project>/.ackee/livelink/<name>/` and imports the `.glb` from
there into `<folder>/<name>.glb` through the same pipeline as any other import, so the model's
`<name>.glb.model.ron` records the received file as its source. The first send imports; every
later send of the same name is a reimport, which keeps entity placement and material
overrides, and imports with the settings the model's `<name>.glb.model.ron` holds at the time,
so an import setting changed in the editor survives the next send. Side-car files are copied
beside the model, at their paths under `<folder>`; one whose name starts with the model file's
name and a dot is renamed to start with `<name>.glb` instead, so it stays the model's. A
`<name>.glb.model.ron` is not copied, since that file is the import's own record of where the
model came from, and the answer says so in its warnings. The whole send is one undo step.

## The answer

The editor answers on the same connection, in the same framing (`ACKL`, a length, JSON), and
closes it:

```json
{ "ok": true, "model": "models/blender/Crate.glb", "reimported": false, "warnings": [] }
```

```json
{ "ok": false, "error": "the token does not match .ackee/livelink.json" }
```

A client should wait up to thirty seconds for the answer: the editor imports between frames.

A request the editor refuses is still read to its end before the answer is sent — the files
the header announced are read and dropped — so a client that writes the whole request before
reading sees why. The exception is a header announcing more than 1 GiB, which is answered at
once; a client that is still writing may then find the connection closed instead. The editor
gives a connection thirty seconds between bytes before it gives up on it.
