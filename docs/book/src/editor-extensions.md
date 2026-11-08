# Editor extensions

A project can add its own tools to the editor: **panels** docked like the editor's own,
**inspectors** for its component types, **gizmos** drawn in the viewport, and **menu items**
under **Tools**. They live in an editor-only library that the editor loads beside the
project's gameplay modules. A packaged game never loads it.

## Writing one in Rust

An extension is a `cdylib` that depends on `ackee_editor_api`:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
ackee_editor_api = { path = "<engine>/crates/ackee_editor_api" }
```

```rust
use ackee_editor_api::{Host, Ui};

fn level_tools(ui: &mut Ui, host: &mut Host) {
    ui.label("Level tools");
    if let Some(entity) = host.selected()
        && ui.button("Double the count")
    {
        let count: f64 = host
            .property(entity, "tools.Spawner", "count")
            .and_then(|c| c.parse().ok())
            .unwrap_or(1.0);
        host.set_property(entity, "tools.Spawner", "count", &(count * 2.0).to_string());
    }
}

fn spawner_inspector(ui: &mut Ui, host: &mut Host, entity: u64) {
    let count = host.property(entity, "tools.Spawner", "count").unwrap_or_default();
    ui.label(&format!("Spawns {count}"));
}

fn spawner_gizmo(host: &mut Host, entity: u64) {
    if let Some([x, y, z]) = host.position(entity) {
        host.line([x, y, z], [x, y + 2.0, z], 0x40c0ffff);
    }
}

fn reset(host: &mut Host) {
    if let Some(entity) = host.selected() {
        host.set_property(entity, "tools.Spawner", "count", "1");
    }
}

ackee_editor_api::editor_extension! {
    name: "level_tools",
    panels: ["Level Tools" => level_tools],
    inspectors: ["tools.Spawner" => spawner_inspector],
    gizmos: ["tools.Spawner" => spawner_gizmo],
    menu_items: ["Level/Reset spawner" => reset],
}
```

`samples/level_tools_extension` is this extension in full.

- A panel's function runs every frame the panel shows. `button` returns whether it was
  clicked, and `checkbox` and `slider` return whether their value changed (and write it).
- An inspector runs for each selected entity that has its component, at the top of the
  Inspector.
- A gizmo runs for each selected entity with its component. Its lines are in world space,
  coloured `0xRRGGBBAA`.
- `property` reads a component property as the scene writes it, such as `2.5`, `true`,
  `"text"` or `[1, 0, 0]`. `set_property` writes one from the same notation as one undo step,
  so an extension's edits undo with the editor's.
- `run_action` runs one of the pipeline's actions with the MCP tool's JSON arguments and gives
  its JSON answer: `batch.rename`, `batch.resize` and `batch.reimport` (Phase 84c's batch
  actions, each with a dry run), source control's `vcs.status` (a page at a time with
  `offset` and `limit`), `vcs.locks`, `vcs.lock`, `vcs.unlock` and `vcs.checkout`, and
  `history.begin_group` and
  `history.end_group`, which make every edit between them one undo step:

  ```rust
  use ackee_editor_api::serde_json::json;
  host.run_action("history.begin_group", &json!({}))?;
  host.set_property(entity, "tools.Spawner", "count", "10");
  host.set_property(entity, "tools.Spawner", "radius", "6");
  host.run_action("history.end_group", &json!({ "label": "Grow spawner" }))?;
  let plan = host.run_action("batch.rename", &json!({ "folder": "props", "find": "Crate", "replace": "Box", "dry_run": true }))?;
  ```

  Paths are relative to the asset root. An action the editor does not know, or arguments it
  refuses, answer `Err` with the reason (`{"error": ...}` on the wire), and so does an editor
  older than the call: the table grew at its end at the same version, and an extension that uses
  `run_action` still loads in an older editor.

## Writing one in C++

The C++ SDK has the same in `<ackee/editor.hpp>`, over the C header `<ackee/editor_api.h>`
(generated from `crates/ackee_editor_api`). `ackee::editor::Ui` and `Host` wrap the editor's
table, and `ACKEE_EDITOR_EXTENSION` writes the entry point:

```cpp
#include <ackee/editor.hpp>

void level_tools(ackee::editor::Ui& ui, ackee::editor::Host& host) {
    ui.label("Level Tools");
    if (auto entity = host.selected(); entity && ui.button("Log the selection")) {
        host.log(host.entity_name(*entity).value_or("(unnamed)"));
    }
}

static const AckeeEditorPanel panels[] = {
    {"Level Tools", ackee::editor::panel<level_tools>},
};
ACKEE_EDITOR_EXTENSION("level_tools", panels, ackee::editor::none_inspectors,
                       ackee::editor::none_gizmos, ackee::editor::none_menu_items)
```

`host.run_action("history.begin_group", "{}")` is the C++ form; it returns the JSON answer as a
`std::string`.

CMake builds it with the SDK's `ackee_add_editor_extension(name SOURCES ...)`.
`samples/level_tools_extension_cpp` is the C++ twin of the Rust sample, and the editor's tests
load both and check they do the same.

The extension ABI has its own version (1), separate from the gameplay ABI.

## Loading it

List the library in `ackee.toml`, relative to the project and without the platform's `lib`
prefix and `.so`/`.dll` suffix:

```toml
[editor]
extensions = ["tools/target/debug/level_tools"]
```

Or pass `--extension path/to/library` to `ackee_editor`. The editor loads a copy, so the build
can overwrite the library while the editor runs. When the file changes, the editor reloads it
and open panels stay open. When it is deleted, its panels, inspectors, gizmos and menu items
go with it. An extension that fails to load is reported in the console, and the editor opens
anyway.

Extensions are for tools a person uses. To automate the editor from outside, use
[MCP](assistants.md).
