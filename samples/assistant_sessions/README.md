# Recorded assistant sessions

Each file here is a session an assistant could have had with `ackee mcp`: the calls it made,
in order, and what it should get back. `crates/ackee_mcp/tests/recorded.rs` replays every one
of them against a fresh copy of the Phase 3 demo, so the sessions are both documentation of
how the tools fit together and a test that they still do.

A session is JSON:

```json
{
  "name": "explore a project",
  "about": "What an assistant does before it changes anything.",
  "steps": [
    { "call": "project.info", "arguments": {}, "expect": { "language": "Rust" } }
  ]
}
```

- `call` and `arguments` are what a client sends as `tools/call`.
- `expect` is matched as a subset of the call's structured content: every key it names has to
  be there with that value, and everything else is ignored. Leave it out to say only that the
  call succeeded.
- `fails` with a string instead says the call comes back with `isError` and a message holding
  that text.

The assets are the demo's, so a session can move the Platform, place a prefab from
`prefabs/` or read `level.ron` without shipping anything of its own.
