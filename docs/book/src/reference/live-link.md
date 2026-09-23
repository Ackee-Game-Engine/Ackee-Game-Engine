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

- `version` is 1. An editor refuses a version it does not know, by name.
- `token` must be the file's token.
- `name` is the model's name in the project: letters, digits, `_`, `-`, `.` and spaces.
- `folder` is where under the asset directory it goes, with forward slashes; the default is
  `live_link`. It must stay inside the asset directory.
- `place` asks the editor to put the model in front of the camera the first time it arrives.
  Later sends of the same name update the model where it already is.
- `files` are relative paths with forward slashes and no `..`; the first is the model, a
  `.glb`, and the rest are side-car files that belong beside it. Together they are at most
  1 GiB.

## What the editor does

It keeps what arrived under `<project>/.ackee/livelink/<name>/` and imports the `.glb` from
there into `<folder>/<name>.glb` through the same pipeline as any other import, so the model's
`<name>.glb.model.ron` records the received file as its source. The first send imports; every
later send of the same name is a reimport, which keeps entity placement and material
overrides. Side-car files are copied beside the model. The whole send is one undo step.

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
