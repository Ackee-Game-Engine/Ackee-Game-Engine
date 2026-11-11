//! A sample editor extension (Phase 47e): tools for a `tools.Spawner` component with `count`
//! and `radius` properties.
//!
//! - The **Level Tools** panel names the selection and doubles a spawner's count.
//! - The spawner's **inspector** says how many it spawns, with a button for one more.
//! - Its **gizmo** draws the spawn radius around it.
//! - **Tools ▸ Level ▸ Reset spawner** puts the selected spawner's count back to one.
//! - **Tools ▸ Level ▸ Grow spawner** sets its count to ten and its radius to six as one undo
//!   step, through the editor's actions (`Host::run_action`, Phase 84c), and logs what the
//!   editor answered, an action it has not got included.
//!
//! `ACKEE_EXTENSION_VARIANT` at build time changes the panel's heading, which is how the
//! editor's tests see a hot reload take.

use ackee_editor_api::{Host, Ui};

const SPAWNER: &str = "tools.Spawner";
const HEADING: &str = match option_env!("ACKEE_EXTENSION_VARIANT") {
    Some(variant) => variant,
    None => "Level tools",
};

fn count(host: &Host, entity: u64) -> Option<i64> {
    host.property(entity, SPAWNER, "count")?
        .parse::<f64>()
        .ok()
        .map(|c| c as i64)
}

fn level_tools(ui: &mut Ui, host: &mut Host) {
    ui.label(HEADING);
    ui.separator();
    let Some(entity) = host.selected() else {
        ui.label("Select a spawner");
        return;
    };
    let name = host
        .entity_name(entity)
        .unwrap_or_else(|| "(unnamed)".into());
    ui.label(&format!("Selected: {name}"));
    if let Some(count) = count(host, entity)
        && ui.button("Double the count")
    {
        host.set_property(entity, SPAWNER, "count", &(count * 2).to_string());
    }
}

fn spawner_inspector(ui: &mut Ui, host: &mut Host, entity: u64) {
    let count = count(host, entity).unwrap_or(0);
    ui.label(&format!("Spawns {count}"));
    if ui.button("One more") {
        host.set_property(entity, SPAWNER, "count", &(count + 1).to_string());
    }
}

fn spawner_gizmo(host: &mut Host, entity: u64) {
    let Some([x, y, z]) = host.position(entity) else {
        return;
    };
    let radius: f32 = host
        .property(entity, SPAWNER, "radius")
        .and_then(|r| r.parse().ok())
        .unwrap_or(1.0);
    const SEGMENTS: usize = 24;
    let point = |i: usize| {
        let angle = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        [x + radius * angle.cos(), y, z + radius * angle.sin()]
    };
    for i in 0..SEGMENTS {
        host.line(point(i), point(i + 1), 0x40c0ffff);
    }
}

fn reset_spawner(host: &mut Host) {
    if let Some(entity) = host.selected()
        && host.set_property(entity, SPAWNER, "count", "1")
    {
        host.log("spawner reset");
    }
}

fn grow_spawner(host: &mut Host) {
    use ackee_editor_api::serde_json::{Value, json};
    let Some(entity) = host.selected() else {
        return;
    };
    let answer = |result: Result<Value, String>| match result {
        Ok(value) => value.to_string(),
        Err(why) => json!({ "error": why }).to_string(),
    };
    let begun = answer(host.run_action("history.begin_group", &json!({})));
    host.log(&begun);
    host.set_property(entity, SPAWNER, "count", "10");
    host.set_property(entity, SPAWNER, "radius", "6");
    let ended = answer(host.run_action("history.end_group", &json!({ "label": "Grow spawner" })));
    host.log(&ended);
    let unknown = answer(host.run_action("batch.shuffle", &Value::Null));
    host.log(&unknown);
}

ackee_editor_api::editor_extension! {
    name: "level_tools",
    panels: ["Level Tools" => level_tools],
    inspectors: ["tools.Spawner" => spawner_inspector],
    gizmos: ["tools.Spawner" => spawner_gizmo],
    menu_items: [
        "Level/Reset spawner" => reset_spawner,
        "Level/Grow spawner" => grow_spawner,
    ],
}
