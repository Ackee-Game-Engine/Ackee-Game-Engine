// A sample editor extension in C++ (Phase 47e): tools for a `tools.Spawner` component with
// `count` and `radius` properties, as samples/level_tools_extension does them in Rust.
//
// - The **Level Tools** panel names the selection and doubles a spawner's count.
// - The spawner's **inspector** says how many it spawns, with a button for one more.
// - Its **gizmo** draws the spawn radius around it.
// - **Tools > Level > Reset spawner** puts the selected spawner's count back to one.
//
// `ACKEE_EXTENSION_VARIANT` at build time changes the panel's heading.

#include <ackee/editor.hpp>

#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <numbers>
#include <optional>
#include <string>

namespace {

using ackee::editor::Host;
using ackee::editor::Ui;

constexpr const char* spawner = "tools.Spawner";

#ifdef ACKEE_EXTENSION_VARIANT
constexpr const char* heading = ACKEE_EXTENSION_VARIANT;
#else
constexpr const char* heading = "Level tools";
#endif

std::optional<std::int64_t> count(const Host& host, std::uint64_t entity) {
    const auto text = host.property(entity, spawner, "count");
    if (!text) {
        return std::nullopt;
    }
    char* end = nullptr;
    const double value = std::strtod(text->c_str(), &end);
    if (end == text->c_str()) {
        return std::nullopt;
    }
    return static_cast<std::int64_t>(value);
}

void level_tools(Ui& ui, Host& host) {
    ui.label(heading);
    ui.separator();
    const auto entity = host.selected();
    if (!entity) {
        ui.label("Select a spawner");
        return;
    }
    const auto name = host.entity_name(*entity).value_or("(unnamed)");
    ui.label("Selected: " + name);
    if (const auto n = count(host, *entity); n && ui.button("Double the count")) {
        host.set_property(*entity, spawner, "count", std::to_string(*n * 2));
    }
}

void spawner_inspector(Ui& ui, Host& host, std::uint64_t entity) {
    const auto n = count(host, entity).value_or(0);
    ui.label("Spawns " + std::to_string(n));
    if (ui.button("One more")) {
        host.set_property(entity, spawner, "count", std::to_string(n + 1));
    }
}

void spawner_gizmo(Host& host, std::uint64_t entity) {
    const auto position = host.position(entity);
    if (!position) {
        return;
    }
    const auto [x, y, z] = *position;
    float radius = 1.0f;
    if (const auto text = host.property(entity, spawner, "radius")) {
        char* end = nullptr;
        const float parsed = std::strtof(text->c_str(), &end);
        if (end != text->c_str()) {
            radius = parsed;
        }
    }
    constexpr int segments = 24;
    const auto point = [&](int i) {
        const float angle = static_cast<float>(i) / static_cast<float>(segments) *
                            (2.0f * std::numbers::pi_v<float>);
        return std::array<float, 3>{x + radius * std::cos(angle), y, z + radius * std::sin(angle)};
    };
    for (int i = 0; i < segments; ++i) {
        host.line(point(i), point(i + 1), 0x40c0ffffu);
    }
}

void reset_spawner(Host& host) {
    if (const auto entity = host.selected();
        entity && host.set_property(*entity, spawner, "count", "1")) {
        host.log("spawner reset");
    }
}

// The count to ten and the radius to six as one undo step, through the editor's actions
// (Phase 84c), logging what the editor answered, as the Rust sample does.
void grow_spawner(Host& host) {
    const auto entity = host.selected();
    if (!entity) {
        return;
    }
    host.log(host.run_action("history.begin_group", "{}"));
    host.set_property(*entity, spawner, "count", "10");
    host.set_property(*entity, spawner, "radius", "6");
    host.log(host.run_action("history.end_group", R"({"label":"Grow spawner"})"));
    host.log(host.run_action("batch.shuffle", ""));
}

const AckeeEditorPanel panels[] = {
    {"Level Tools", ackee::editor::panel<level_tools>},
};
const AckeeEditorInspector inspectors[] = {
    {"tools.Spawner", ackee::editor::inspector<spawner_inspector>},
};
const AckeeEditorGizmo gizmos[] = {
    {"tools.Spawner", ackee::editor::gizmo<spawner_gizmo>},
};
const AckeeEditorMenuItem menu_items[] = {
    {"Level/Reset spawner", ackee::editor::menu_item<reset_spawner>},
    {"Level/Grow spawner", ackee::editor::menu_item<grow_spawner>},
};

}  // namespace

ACKEE_EDITOR_EXTENSION("level_tools", panels, inspectors, gizmos, menu_items)
