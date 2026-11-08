// Ackee editor extensions in C++ (Phase 47e).
//
// An editor extension is a library the editor loads beside the project's gameplay modules, and
// only in the editor: a packaged game never sees it. It registers panels, inspectors for its
// component types, gizmos and Tools menu items, through the C ABI in <ackee/editor_api.h>,
// which is versioned apart from the gameplay ABI and does not change it.
//
// `Ui` and `Host` wrap the editor's table, as the Rust crate `ackee_editor_api` does, and
// `ACKEE_EDITOR_EXTENSION` writes the entry point:
//
//     void level_tools(ackee::editor::Ui& ui, ackee::editor::Host& host) { ui.label("Hello"); }
//
//     static const AckeeEditorPanel panels[] = {
//         {"Level Tools", ackee::editor::panel<level_tools>},
//     };
//     ACKEE_EDITOR_EXTENSION("level_tools", panels, ackee::editor::none_inspectors,
//                            ackee::editor::none_gizmos, ackee::editor::none_menu_items)
//
// Drawing is immediate-mode: a panel's function is called every frame the panel shows. A
// button answers whether it was clicked since the last frame, a checkbox or slider whether its
// value changed (and writes it). Scene changes go through `Host::set_property`, one undo step
// each, so an extension's edits undo with the editor's.

#pragma once

#include <ackee/editor_api.h>

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <iterator>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace ackee::editor {

namespace detail {

inline const AckeeEditorApi*& api_slot() {
    static const AckeeEditorApi* api = nullptr;
    return api;
}

inline const AckeeEditorApi& api() { return *api_slot(); }

/// Answers what a `(out, capacity) -> length` call writes, growing the buffer once if needed.
template <class Call>
std::optional<std::string> read_string(Call call) {
    std::vector<char> buffer(256);
    auto length = call(buffer.data(), static_cast<std::uint32_t>(buffer.size()));
    if (length >= buffer.size()) {
        buffer.resize(length + 1);
        length = call(buffer.data(), static_cast<std::uint32_t>(buffer.size()));
    }
    if (length == 0) {
        return std::nullopt;
    }
    return std::string(buffer.data());
}

}  // namespace detail

/// The size of the table's first version (Phase 47e), before `run_action`: an editor's table is
/// at least this big, and entries past it are read only where its `size` reaches them.
inline constexpr std::uint32_t first_api_size = offsetof(AckeeEditorApi, run_action);

/// Keeps the editor's table for `Ui` and `Host`; `ACKEE_EDITOR_EXTENSION` calls it. False for a
/// table of another version, or smaller than the first version's.
inline bool set_api(const AckeeEditorApi* api) {
    if (api == nullptr || api->version != ACKEE_EDITOR_API_VERSION || api->size < first_api_size) {
        return false;
    }
    detail::api_slot() = api;
    return true;
}

/// Widgets, in a panel or inspector, for the length of the draw call.
class Ui {
public:
    explicit Ui(AckeeEditorUi* ui) : ui_(ui) {}

    void label(std::string_view text) {
        const std::string s(text);
        detail::api().label(ui_, s.c_str());
    }

    bool button(std::string_view text) {
        const std::string s(text);
        return detail::api().button(ui_, s.c_str());
    }

    bool checkbox(std::string_view text, bool& value) {
        const std::string s(text);
        return detail::api().checkbox(ui_, s.c_str(), &value);
    }

    bool slider(std::string_view text, float& value, float min, float max) {
        const std::string s(text);
        return detail::api().slider(ui_, s.c_str(), &value, min, max);
    }

    void separator() { detail::api().separator(ui_); }

private:
    AckeeEditorUi* ui_;
};

/// The editor, for the length of the call it was handed to.
class Host {
public:
    explicit Host(AckeeEditorHost* host) : host_(host) {}

    /// The selected entity, if any.
    std::optional<std::uint64_t> selected() const {
        const auto bits = detail::api().selected(host_);
        return bits != 0 ? std::optional<std::uint64_t>(bits) : std::nullopt;
    }

    std::optional<std::string> entity_name(std::uint64_t entity) const {
        return detail::read_string([&](char* out, std::uint32_t capacity) {
            return detail::api().entity_name(host_, entity, out, capacity);
        });
    }

    /// A component property as the scene writes it (a RON literal: `2.5`, `true`, `"text"`).
    std::optional<std::string> property(std::uint64_t entity, std::string_view component,
                                        std::string_view property) const {
        const std::string c(component), p(property);
        return detail::read_string([&](char* out, std::uint32_t capacity) {
            return detail::api().get_property(host_, entity, c.c_str(), p.c_str(), out,
                                              capacity);
        });
    }

    /// Sets a component property from a RON literal, as one undo step. Whether it could.
    bool set_property(std::uint64_t entity, std::string_view component, std::string_view property,
                      std::string_view value) {
        const std::string c(component), p(property), v(value);
        return detail::api().set_property(host_, entity, c.c_str(), p.c_str(), v.c_str());
    }

    std::optional<std::array<float, 3>> position(std::uint64_t entity) const {
        std::array<float, 3> out{};
        if (!detail::api().position(host_, entity, out.data())) {
            return std::nullopt;
        }
        return out;
    }

    /// A line in the viewport this frame, in world space, in `0xRRGGBBAA`.
    void line(const std::array<float, 3>& from, const std::array<float, 3>& to,
              std::uint32_t rgba) {
        detail::api().gizmo_line(host_, from.data(), to.data(), rgba);
    }

    /// A line in the editor's console.
    void log(std::string_view text) {
        const std::string s(text);
        detail::api().log(host_, s.c_str());
    }

    /// Runs one of the editor's actions (Phase 84c) with the MCP tool of the same name's
    /// arguments as a JSON object: `batch.rename`, `batch.resize`, `batch.reimport`,
    /// `vcs.status`, `vcs.locks`, `vcs.lock`, `vcs.unlock`, `vcs.checkout`,
    /// `history.begin_group`, `history.end_group`. The JSON result
    /// as the tool gives it, or `{"error": why}` (also when the editor is older than the call).
    std::string run_action(std::string_view action, std::string_view args_json = "{}") {
        const AckeeEditorApi& api = detail::api();
        if (api.size < offsetof(AckeeEditorApi, run_action) + sizeof(api.run_action) || api.run_action == nullptr) {
            return R"json({"error":"this editor is older than `run_action` (Phase 84c)"})json";
        }
        const std::string a(action), args(args_json);
        std::vector<char> buffer(1024);
        auto length = api.run_action(host_, a.c_str(), args.c_str(), buffer.data(),
                                     static_cast<std::uint32_t>(buffer.size()));
        if (length < 0) {
            // The result did not fit: read it again, without running the action twice.
            buffer.resize(static_cast<std::size_t>(-static_cast<std::int64_t>(length)));
            length = api.run_action(host_, nullptr, nullptr, buffer.data(), static_cast<std::uint32_t>(buffer.size()));
        }
        if (length < 0 || static_cast<std::size_t>(length) >= buffer.size()) {
            return R"({"error":"the editor's answer did not fit"})";
        }
        return std::string(buffer.data(), static_cast<std::size_t>(length));
    }

private:
    AckeeEditorHost* host_;
};

/// A panel's draw function for the table, from `void(Ui&, Host&)`.
template <void (*Draw)(Ui&, Host&)>
void panel(AckeeEditorUi* ui, AckeeEditorHost* host) {
    Ui u(ui);
    Host h(host);
    Draw(u, h);
}

/// An inspector's draw function, from `void(Ui&, Host&, std::uint64_t entity)`.
template <void (*Draw)(Ui&, Host&, std::uint64_t)>
void inspector(AckeeEditorUi* ui, AckeeEditorHost* host, std::uint64_t entity) {
    Ui u(ui);
    Host h(host);
    Draw(u, h, entity);
}

/// A gizmo's draw function, from `void(Host&, std::uint64_t entity)`.
template <void (*Draw)(Host&, std::uint64_t)>
void gizmo(AckeeEditorHost* host, std::uint64_t entity) {
    Host h(host);
    Draw(h, entity);
}

/// A menu item's function, from `void(Host&)`.
template <void (*Run)(Host&)>
void menu_item(AckeeEditorHost* host) {
    Host h(host);
    Run(h);
}

/// Empty lists, for an extension that registers none of a kind.
inline constexpr std::array<AckeeEditorPanel, 0> none_panels{};
inline constexpr std::array<AckeeEditorInspector, 0> none_inspectors{};
inline constexpr std::array<AckeeEditorGizmo, 0> none_gizmos{};
inline constexpr std::array<AckeeEditorMenuItem, 0> none_menu_items{};

/// The pointer to a list's first entry, or null for an empty one.
template <class List>
constexpr auto first(const List& list) {
    return std::size(list) == 0 ? nullptr : std::data(list);
}

}  // namespace ackee::editor

/// Writes the extension's entry point: its name and its lists of panels, inspectors, gizmos and
/// menu items (arrays of the ABI's structs, which must outlive the library's load).
#define ACKEE_EDITOR_EXTENSION(name, panels, inspectors, gizmos, menu_items)                     \
    ACKEE_EDITOR_EXPORT const AckeeEditorExtensionDesc* ackee_editor_extension_init(            \
        const AckeeEditorApi* api) {                                                            \
        if (!::ackee::editor::set_api(api)) {                                                   \
            return nullptr;                                                                     \
        }                                                                                       \
        static const AckeeEditorExtensionDesc desc = {                                          \
            ACKEE_EDITOR_API_VERSION,                                                           \
            name,                                                                               \
            ::ackee::editor::first(panels),                                                     \
            static_cast<uint32_t>(std::size(panels)),                                           \
            ::ackee::editor::first(inspectors),                                                 \
            static_cast<uint32_t>(std::size(inspectors)),                                       \
            ::ackee::editor::first(gizmos),                                                     \
            static_cast<uint32_t>(std::size(gizmos)),                                           \
            ::ackee::editor::first(menu_items),                                                 \
            static_cast<uint32_t>(std::size(menu_items)),                                       \
        };                                                                                      \
        return &desc;                                                                           \
    }
