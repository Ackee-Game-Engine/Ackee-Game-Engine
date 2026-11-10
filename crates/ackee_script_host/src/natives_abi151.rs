//! ABI 1.51's calls as graph nodes (ADR 0125), by area.
//!
//! Unlike the older nodes, which call through [`HOST_API`](crate::api::HOST_API)'s `extern "C"`
//! entries in `unsafe` blocks, these call the safe engine function behind each row of
//! `abi_table.rs` directly, through the row's own mode ([`host`], [`parallel`], [`own`]); an
//! out-parameter is the host's own memory ([`ackee_abi_core::Out::to`] and the like). A graph
//! therefore gets exactly what a module's call gets, the decoding of the module's pointers
//! aside, and the nodes add no `unsafe`.

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_script_api::*;

use crate::api::HostState;
use crate::natives::{Native, results};
use crate::natives_api::{
    IMPURE, PURE, boolean, color, entity, int, number, out_v3, quat, rect, unsigned, v3, wide,
};
use crate::natives_context::{context, float, target, text, vec};

/// An engine function through the `host` mode: refused in a parallel tick.
pub(crate) fn host<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    crate::api::with_host(host, default, f)
}

/// An engine function through the `parallel` mode.
pub(crate) fn parallel<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    crate::api::with_host_parallel_safe(host, default, f)
}

/// An engine function through the `own(entity)` mode: in a parallel tick, only for the
/// callback's own entity.
pub(crate) fn own<T: Clone>(
    host: *mut c_void,
    entity: AckeeEntity,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    crate::api::with_host_own_entity(host, crate::from_abi_entity(entity), default, f)
}

/// Text an engine function writes through a [`TextOut`](ackee_abi_core::TextOut) answering
/// its whole length, read as a module's SDK reads it: into a buffer, and again into a bigger
/// one when it did not fit.
pub(crate) fn read_text(mut read: impl FnMut(ackee_abi_core::TextOut<'_>) -> usize) -> String {
    let mut buffer = vec![0u8; 64];
    let length = read(ackee_abi_core::TextOut::to(&mut buffer));
    if length > buffer.len() {
        buffer.resize(length, 0);
        let again = read(ackee_abi_core::TextOut::to(&mut buffer));
        buffer.truncate(again.min(length));
    } else {
        buffer.truncate(length);
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Every ABI 1.51 node, area by area, in the order of the table.
pub(crate) fn natives() -> Vec<Native> {
    let mut natives = Vec::new();
    natives.extend(two_d());
    natives.extend(weather_surfaces());
    natives.extend(far_field());
    natives.extend(entity_materials());
    natives.extend(fx_channels());
    natives.extend(text_extras());
    natives.extend(online());
    natives.extend(instruments());
    natives.extend(servers());
    natives.extend(game_rules());
    natives.extend(mix_desk());
    natives.extend(splines());
    natives.extend(animators());
    natives.extend(procedural());
    natives.extend(spawn_with());
    natives.extend(cinematics());
    natives.extend(ui_designer());
    natives.extend(low_latency());
    natives
}

// ----- 2D (Phases 58d and 58c) ---------------------------------------------------------------

fn two_d() -> Vec<Native> {
    vec![
        context(
            "skeleton_2d_events",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "skeleton_2d_events",
                &[
                    ("names", TypeDesc::Array(Box::new(TypeDesc::String))),
                    ("kinds", TypeDesc::Array(Box::new(TypeDesc::I32))),
                ],
            )),
            |host, me, args| {
                let who = target(me, &args[0]);
                let count = own(host, who, 0, |state, world| {
                    crate::api_two_d::skeleton2d_event_count(state, world, who)
                });
                let (mut names, mut kinds) = (Vec::new(), Vec::new());
                for index in 0..count {
                    let mut kind = ACKEE_SKELETON_EVENT_EVENT;
                    let mut found = true;
                    let name = read_text(|out| {
                        let length = own(host, who, -1, |state, world| {
                            crate::api_two_d::skeleton2d_event(
                                state,
                                world,
                                who,
                                index,
                                out,
                                ackee_abi_core::OptOut::to(Some(&mut kind)),
                            )
                        });
                        found = length >= 0;
                        usize::try_from(length).unwrap_or(0)
                    });
                    if found {
                        names.push(PropertyValue::String(name));
                        kinds.push(PropertyValue::I32(kind));
                    }
                }
                Ok(Some(results(vec![
                    ("names", PropertyValue::Array(names)),
                    ("kinds", PropertyValue::Array(kinds)),
                ])))
            },
        )
        .at(
            "2D|Skeletons",
            &["skeleton2d_event_count", "skeleton2d_event"],
        ),
        context(
            "set_light_2d_shape",
            IMPURE,
            &[
                entity(),
                ("height", TypeDesc::F32),
                ("softness", TypeDesc::F32),
                ("penetration", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (height, softness, penetration) =
                    (float(&args[1]), float(&args[2]), float(&args[3]));
                let set = own(host, who, false, |state, world| {
                    crate::api_two_d::light2d_set_shape(
                        state,
                        world,
                        who,
                        height,
                        softness,
                        penetration,
                    )
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("2D|Lights", &["light2d_set_shape"]),
    ]
}

// ----- Weather surfaces and the weather an entity feels (Phases 53f and 54a) -------------------

/// A surface node: a world point in, a number out, through the row's engine function.
fn surface_node(
    name: &'static str,
    covers: &'static [&'static str],
    call: crate::natives_context::ContextFn,
) -> Native {
    context(
        name,
        PURE,
        &[("location", TypeDesc::Vec3)],
        Some(TypeDesc::F32),
        call,
    )
    .at("Weather|Surfaces", covers)
}

fn weather_surfaces() -> Vec<Native> {
    vec![
        surface_node(
            "deep_snow_resistance",
            &["weather_deep_snow_resistance"],
            |host, _, args| {
                let at = v3(&args[0]);
                let value = parallel(host, 0.0, |state, world| {
                    crate::api_weather_map::weather_deep_snow_resistance(state, world, at)
                });
                Ok(Some(PropertyValue::F32(value)))
            },
        ),
        surface_node(
            "deep_snow_at",
            &["weather_deep_snow_depth"],
            |host, _, args| {
                let at = v3(&args[0]);
                let value = parallel(host, 0.0, |state, world| {
                    crate::api_weather_map::weather_deep_snow_depth(state, world, at)
                });
                Ok(Some(PropertyValue::F32(value)))
            },
        ),
        surface_node("mud_at", &["weather_mud"], |host, _, args| {
            let at = v3(&args[0]);
            let value = parallel(host, 0.0, |state, world| {
                crate::api_weather_map::weather_mud(state, world, at)
            });
            Ok(Some(PropertyValue::F32(value)))
        }),
        context(
            "weather_for",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "weather_for",
                &[
                    ("found", TypeDesc::Bool),
                    ("cloud_cover", TypeDesc::F32),
                    ("cloud_type", TypeDesc::F32),
                    ("precipitation", TypeDesc::F32),
                    ("temperature", TypeDesc::F32),
                    ("humidity", TypeDesc::F32),
                    ("wind_direction", TypeDesc::F32),
                    ("wind_speed", TypeDesc::F32),
                    ("fog_density", TypeDesc::F32),
                    ("lightning_rate", TypeDesc::F32),
                    ("visibility", TypeDesc::F32),
                    ("kind", TypeDesc::I32),
                ],
            )),
            |host, me, args| {
                let who = target(me, &args[0]);
                let mut out = AckeeWeatherSample::default();
                let found = parallel(host, false, |state, world| {
                    crate::api_weather_map::weather_for(
                        state,
                        world,
                        who,
                        ackee_abi_core::OptOut::to(Some(&mut out)),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("cloud_cover", PropertyValue::F32(out.cloud_cover)),
                    ("cloud_type", PropertyValue::F32(out.cloud_type)),
                    ("precipitation", PropertyValue::F32(out.precipitation)),
                    ("temperature", PropertyValue::F32(out.temperature)),
                    ("humidity", PropertyValue::F32(out.humidity)),
                    ("wind_direction", PropertyValue::F32(out.wind_direction)),
                    ("wind_speed", PropertyValue::F32(out.wind_speed)),
                    ("fog_density", PropertyValue::F32(out.fog_density)),
                    ("lightning_rate", PropertyValue::F32(out.lightning_rate)),
                    ("visibility", PropertyValue::F32(out.visibility)),
                    ("kind", PropertyValue::I32(out.kind as i32)),
                ])))
            },
        )
        .at("Weather|Map", &["weather_for"]),
    ]
}

// ----- The far field (Phase 77) --------------------------------------------------------------

fn far_field() -> Vec<Native> {
    vec![
        context(
            "set_data_layer",
            IMPURE,
            &[("name", TypeDesc::String), ("on", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (name, on) = (text(&args[0]), boolean(&args[1]));
                let set = self::host(host, false, |state, world| {
                    crate::api_far_field::data_layer_set(state, world, name, on)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("World|Layers", &["data_layer_set"]),
        context(
            "data_layer",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::I32),
            |host, _, args| {
                let name = text(&args[0]);
                let on = parallel(host, -1, |state, world| {
                    crate::api_far_field::data_layer_get(state, world, name)
                });
                Ok(Some(PropertyValue::I32(on)))
            },
        )
        .at("World|Layers", &["data_layer_get"]),
        context(
            "grid_cell_state",
            PURE,
            &[("layer", TypeDesc::String), ("position", TypeDesc::Vec3)],
            Some(TypeDesc::I32),
            |host, _, args| {
                let (layer, at) = (text(&args[0]), v3(&args[1]));
                let state = parallel(host, ACKEE_GRID_CELL_NONE, |state, world| {
                    crate::api_far_field::grid_cell_state(state, world, layer, at)
                });
                Ok(Some(PropertyValue::I32(state)))
            },
        )
        .at("World|Streaming", &["grid_cell_state"]),
        context(
            "world_ready_at",
            PURE,
            &[("position", TypeDesc::Vec3)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let at = v3(&args[0]);
                let ready = parallel(host, false, |state, world| {
                    crate::api_far_field::grid_ready_at(state, world, at)
                });
                Ok(Some(PropertyValue::Bool(ready)))
            },
        )
        .at("World|Streaming", &["grid_ready_at"]),
        context(
            "world_streaming_held",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let held = parallel(host, false, crate::api_far_field::grid_hold_clock);
                Ok(Some(PropertyValue::Bool(held)))
            },
        )
        .at("World|Streaming", &["grid_hold_clock"]),
    ]
}

// ----- Materials on one entity (Phase 74c) ---------------------------------------------------

fn entity_materials() -> Vec<Native> {
    vec![
        context(
            "set_entity_material_parameter",
            IMPURE,
            &[
                entity(),
                ("name", TypeDesc::String),
                ("value", TypeDesc::Vec4),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, name, value) = (target(me, &args[0]), text(&args[1]), vec(&args[2]));
                let status = self::host(host, ACKEE_ERROR, |state, world| {
                    crate::api_render_extras::material_entity_parameter_set(
                        state, world, who, name, value,
                    )
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Rendering|Materials", &["material_entity_parameter_set"]),
        context(
            "entity_material_parameter",
            PURE,
            &[entity(), ("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "entity_material_parameter",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::Vec4)],
            )),
            |host, me, args| {
                let (who, name) = (target(me, &args[0]), text(&args[1]));
                let mut value = [0.0f32; 4];
                let status = parallel(host, ACKEE_ERROR, |state, world| {
                    crate::api_render_extras::material_entity_parameter_get(
                        state,
                        world,
                        who,
                        name,
                        ackee_abi_core::Out::to(&mut value),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(status == ACKEE_OK)),
                    ("value", PropertyValue::Vec4(value)),
                ])))
            },
        )
        .at("Rendering|Materials", &["material_entity_parameter_get"]),
        context(
            "clear_entity_material_parameters",
            IMPURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let status = self::host(host, ACKEE_ERROR, |state, world| {
                    crate::api_render_extras::material_entity_parameters_clear(state, world, who)
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Rendering|Materials", &["material_entity_parameters_clear"]),
    ]
}

// ----- Effects' data channels (Phases 76d and 76f) -------------------------------------------

fn fx_channels() -> Vec<Native> {
    vec![
        context(
            "write_to_channel",
            IMPURE,
            &[
                ("channel", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("normal", TypeDesc::Vec3),
                ("strength", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let channel = text(&args[0]);
                let event = AckeeChannelEvent {
                    struct_size: size_of::<AckeeChannelEvent>() as u32,
                    position: v3(&args[1]),
                    normal: v3(&args[2]),
                    strength: float(&args[3]),
                };
                let written = self::host(host, false, |state, world| {
                    crate::api_render_extras::fx_channel_write(state, world, channel, event)
                });
                Ok(Some(PropertyValue::Bool(written)))
            },
        )
        .at("Effects", &["fx_channel_write"]),
        context(
            "channel_stats",
            PURE,
            &[("channel", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "channel_stats",
                &[
                    ("found", TypeDesc::Bool),
                    ("written", TypeDesc::U64),
                    ("taken", TypeDesc::U64),
                    ("culled", TypeDesc::U64),
                    ("over_budget", TypeDesc::U64),
                    ("particles", TypeDesc::U64),
                ],
            )),
            |host, _, args| {
                let channel = text(&args[0]);
                let mut out = [0u64; 5];
                let found = parallel(host, false, |state, world| {
                    crate::api_render_extras::fx_channel_stats(
                        state,
                        world,
                        channel,
                        ackee_abi_core::OptOut::to(Some(&mut out)),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("written", PropertyValue::U64(out[ACKEE_CHANNEL_WRITTEN])),
                    ("taken", PropertyValue::U64(out[ACKEE_CHANNEL_TAKEN])),
                    ("culled", PropertyValue::U64(out[ACKEE_CHANNEL_CULLED])),
                    (
                        "over_budget",
                        PropertyValue::U64(out[ACKEE_CHANNEL_OVER_BUDGET]),
                    ),
                    (
                        "particles",
                        PropertyValue::U64(out[ACKEE_CHANNEL_PARTICLES]),
                    ),
                ])))
            },
        )
        .at("Effects", &["fx_channel_stats"]),
    ]
}

// ----- Text (Phases 70c, 70d and 70f) ----------------------------------------------------------

fn text_extras() -> Vec<Native> {
    vec![
        context(
            "composition",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "composition",
                &[
                    ("composing", TypeDesc::Bool),
                    ("text", TypeDesc::String),
                    ("caret", TypeDesc::U32),
                ],
            )),
            |host, _, _| {
                let mut caret = 0u32;
                let composed = read_text(|out| {
                    parallel(host, 0, |state, world| {
                        crate::api_text::input_composition(
                            state,
                            world,
                            out,
                            ackee_abi_core::OptOut::to(Some(&mut caret)),
                        )
                    }) as usize
                });
                Ok(Some(results(vec![
                    ("composing", PropertyValue::Bool(!composed.is_empty())),
                    ("text", PropertyValue::String(composed)),
                    ("caret", PropertyValue::U32(caret)),
                ])))
            },
        )
        .at("Input|Text", &["input_composition"]),
        // A rectangle with no height lets the platform place the candidate window.
        context(
            "set_ime_area",
            IMPURE,
            &[("area", TypeDesc::Vec4)],
            None,
            |host, _, args| {
                let area = rect(&args[0]);
                let area = (area.height > 0.0).then_some(area);
                self::host(host, (), |state, world| {
                    crate::api_text::input_ime_area(state, world, area)
                });
                Ok(None)
            },
        )
        .at("Input|Text", &["input_ime_area"]),
        context(
            "clipboard",
            PURE,
            &[],
            Some(TypeDesc::String),
            |host, _, _| {
                let text = read_text(|out| {
                    self::host(host, 0, |state, world| {
                        crate::api_text::clipboard_get(state, world, out)
                    })
                });
                Ok(Some(PropertyValue::String(text)))
            },
        )
        .at("Input|Text", &["clipboard_get"]),
        context(
            "set_clipboard",
            IMPURE,
            &[("text", TypeDesc::String)],
            None,
            |host, _, args| {
                let value = text(&args[0]);
                self::host(host, (), |state, world| {
                    crate::api_text::clipboard_set(state, world, value)
                });
                Ok(None)
            },
        )
        .at("Input|Text", &["clipboard_set"]),
        context(
            "ui_text_styled",
            IMPURE,
            &[
                ("font", TypeDesc::U32),
                ("position", TypeDesc::Vec2),
                ("size", TypeDesc::F32),
                ("max_width", TypeDesc::F32),
                ("color", TypeDesc::Color),
                ("align", TypeDesc::I32),
                ("text", TypeDesc::String),
                ("distance_field", TypeDesc::Bool),
                ("justify", TypeDesc::Bool),
                ("ellipsis", TypeDesc::Bool),
                ("max_lines", TypeDesc::U32),
                ("letter_spacing", TypeDesc::F32),
                ("line_height", TypeDesc::F32),
                ("outline_width", TypeDesc::F32),
                ("outline_color", TypeDesc::Color),
                ("shadow_offset", TypeDesc::Vec2),
                ("shadow_softness", TypeDesc::F32),
                ("shadow_color", TypeDesc::Color),
            ],
            None,
            |host, _, args| {
                let [x, y, _, _] = vec(&args[1]);
                let [sx, sy, _, _] = vec(&args[15]);
                let flag = |i: usize, bit: u32| if boolean(&args[i]) { bit } else { 0 };
                let style = AckeeTextStyle {
                    struct_size: size_of::<AckeeTextStyle>() as u32,
                    flags: flag(7, ACKEE_TEXT_DISTANCE_FIELD)
                        | flag(8, ACKEE_TEXT_JUSTIFY)
                        | flag(9, ACKEE_TEXT_ELLIPSIS),
                    max_lines: unsigned(&args[10]),
                    letter_spacing: float(&args[11]),
                    line_height: float(&args[12]),
                    outline_width: float(&args[13]),
                    outline_color: color(&args[14]),
                    shadow_offset: AckeeVec2 { x: sx, y: sy },
                    shadow_softness: float(&args[16]),
                    shadow_color: color(&args[17]),
                };
                let (font, size, max_width) =
                    (unsigned(&args[0]), float(&args[2]), float(&args[3]));
                let (tint, align, value) = (color(&args[4]), unsigned(&args[5]), text(&args[6]));
                self::host(host, (), |state, world| {
                    crate::api_text::ui_text_styled(
                        state,
                        world,
                        font,
                        x,
                        y,
                        size,
                        max_width,
                        Some(tint),
                        align,
                        value,
                        style,
                    )
                });
                Ok(None)
            },
        )
        .at("UI|Text", &["ui_text_styled"]),
        context(
            "set_locale",
            IMPURE,
            &[("locale", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let locale = text(&args[0]);
                let set = self::host(host, false, |state, world| {
                    crate::api_text::locale_set(state, world, locale)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Text|Strings", &["locale_set"]),
    ]
}

// ----- Online (Phases 69b and 69c) -------------------------------------------------------------

fn online() -> Vec<Native> {
    vec![
        context(
            "request_scores",
            IMPURE,
            &[
                ("board", TypeDesc::String),
                ("range", TypeDesc::I32),
                ("first_or_before", TypeDesc::I32),
                ("last_or_after", TypeDesc::I32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let board = text(&args[0]);
                let (range, a, b) = (int(&args[1]), int(&args[2]), int(&args[3]));
                let asked = self::host(host, false, |state, world| {
                    crate::api_online::leaderboard_request(state, world, board, range, a, b)
                });
                Ok(Some(PropertyValue::Bool(asked)))
            },
        )
        .at("Game|Platform", &["leaderboard_request"]),
        context(
            "score_count",
            PURE,
            &[("board", TypeDesc::String)],
            Some(TypeDesc::I32),
            |host, _, args| {
                let board = text(&args[0]);
                let count = self::host(host, -1, |state, world| {
                    crate::api_online::leaderboard_count(state, world, board)
                });
                Ok(Some(PropertyValue::I32(count)))
            },
        )
        .at("Game|Platform", &["leaderboard_count"]),
        context(
            "score_at",
            PURE,
            &[("board", TypeDesc::String), ("index", TypeDesc::U32)],
            Some(crate::natives::outputs_struct(
                "score_at",
                &[
                    ("found", TypeDesc::Bool),
                    ("rank", TypeDesc::U32),
                    ("name", TypeDesc::String),
                    ("score", TypeDesc::I64),
                ],
            )),
            |host, _, args| {
                let (board, index) = (text(&args[0]), unsigned(&args[1]));
                let (mut rank, mut score, mut found) = (0u32, 0i64, false);
                let name = read_text(|out| {
                    let mut length = 0usize;
                    found = self::host(host, false, |state, world| {
                        crate::api_online::leaderboard_entry(
                            state,
                            world,
                            board,
                            index,
                            ackee_abi_core::OptOut::to(Some(&mut rank)),
                            ackee_abi_core::OptOut::to(Some(&mut score)),
                            out,
                            ackee_abi_core::OptOut::to(Some(&mut length)),
                        )
                    });
                    length
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("rank", PropertyValue::U32(rank)),
                    ("name", PropertyValue::String(name)),
                    ("score", PropertyValue::I64(score)),
                ])))
            },
        )
        .at("Game|Platform", &["leaderboard_entry"]),
        // One filter, none for an empty key; a module's query holds up to eight.
        context(
            "search_lobbies",
            IMPURE,
            &[
                ("key", TypeDesc::String),
                ("comparison", TypeDesc::I32),
                ("is_number", TypeDesc::Bool),
                ("text", TypeDesc::String),
                ("number", TypeDesc::I64),
                ("open_slots", TypeDesc::U32),
                ("distance", TypeDesc::I32),
                ("max_results", TypeDesc::U32),
            ],
            Some(TypeDesc::I32),
            |host, _, args| {
                use ackee_platform_services::{LobbyFilter, LobbyQuery, LobbyValue};
                let key = text(&args[0]);
                let number = match &args[4] {
                    PropertyValue::I64(n) => *n,
                    other => i64::from(int(other)),
                };
                let filter = if key.is_empty() {
                    None
                } else {
                    match crate::api_online::lobby_comparison(int(&args[1])) {
                        Some(comparison) => Some(LobbyFilter {
                            key: key.to_owned(),
                            comparison,
                            value: if boolean(&args[2]) {
                                LobbyValue::Number(number)
                            } else {
                                LobbyValue::Text(text(&args[3]).to_owned())
                            },
                        }),
                        None => return Ok(Some(PropertyValue::I32(-1))),
                    }
                };
                let Some(distance) = crate::api_online::lobby_distance(int(&args[6])) else {
                    return Ok(Some(PropertyValue::I32(-1)));
                };
                let (open_slots, max_results) = (unsigned(&args[5]), unsigned(&args[7]));
                let query = LobbyQuery {
                    filters: filter.into_iter().collect(),
                    open_slots: (open_slots > 0).then_some(open_slots),
                    distance,
                    max_results: (max_results > 0).then_some(max_results),
                };
                let found = self::host(host, -1, |_, world| {
                    crate::api_online::search_lobbies(world, &query)
                });
                Ok(Some(PropertyValue::I32(found)))
            },
        )
        .at("Game|Platform", &["lobby_search"]),
        context(
            "lobby_result",
            PURE,
            &[("index", TypeDesc::U32), ("key", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "lobby_result",
                &[
                    ("found", TypeDesc::Bool),
                    ("id", TypeDesc::U64),
                    ("members", TypeDesc::U32),
                    ("max_members", TypeDesc::U32),
                    ("value", TypeDesc::String),
                ],
            )),
            |host, _, args| {
                let (index, key) = (unsigned(&args[0]), text(&args[1]));
                let (mut members, mut max_members) = (0u32, 0u32);
                let id = self::host(host, 0, |state, world| {
                    crate::api_online::lobby_search_result(
                        state,
                        world,
                        index,
                        ackee_abi_core::OptOut::to(Some(&mut members)),
                        ackee_abi_core::OptOut::to(Some(&mut max_members)),
                    )
                });
                let value = read_text(|out| {
                    self::host(host, 0, |state, world| {
                        crate::api_online::lobby_search_data(state, world, index, key, out)
                    })
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(id != 0)),
                    ("id", PropertyValue::U64(id)),
                    ("members", PropertyValue::U32(members)),
                    ("max_members", PropertyValue::U32(max_members)),
                    ("value", PropertyValue::String(value)),
                ])))
            },
        )
        .at(
            "Game|Platform",
            &["lobby_search_result", "lobby_search_data"],
        ),
        context(
            "net_refusal",
            PURE,
            &[],
            Some(TypeDesc::String),
            |host, _, _| {
                let why = read_text(|out| {
                    self::host(host, 0, |state, world| {
                        crate::api_online::net_refusal(state, world, out)
                    })
                });
                Ok(Some(PropertyValue::String(why)))
            },
        )
        .at("Networking", &["net_refusal"]),
    ]
}

// ----- Instruments (Phases 85b and 85c) -----------------------------------------------------------

fn instruments() -> Vec<Native> {
    vec![
        context(
            "register_console_variable",
            IMPURE,
            &[
                ("name", TypeDesc::String),
                ("kind", TypeDesc::U32),
                ("default_value", TypeDesc::String),
                ("help", TypeDesc::String),
                ("choices", TypeDesc::String),
                ("min", TypeDesc::F64),
                ("max", TypeDesc::F64),
                ("shipping", TypeDesc::Bool),
                ("cheat", TypeDesc::Bool),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let flags = if boolean(&args[7]) {
                    ACKEE_CVAR_SHIPPING
                } else {
                    0
                } | if boolean(&args[8]) {
                    ACKEE_CVAR_CHEAT
                } else {
                    0
                };
                let desc = AckeeCvarDesc {
                    struct_size: size_of::<AckeeCvarDesc>() as u32,
                    kind: unsigned(&args[1]),
                    min: number(&args[5]),
                    max: number(&args[6]),
                    flags,
                };
                let status = self::host(host, ACKEE_ERROR, |state, world| {
                    crate::api_instruments::cvar_register(
                        state,
                        world,
                        text(&args[0]),
                        text(&args[2]),
                        text(&args[3]),
                        text(&args[4]),
                        desc,
                    )
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Debug|Console", &["cvar_register"]),
        context(
            "console_variable",
            PURE,
            &[("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "console_variable",
                &[
                    ("found", TypeDesc::Bool),
                    ("on", TypeDesc::Bool),
                    ("number", TypeDesc::F64),
                    ("text", TypeDesc::String),
                ],
            )),
            |host, _, args| {
                let name = text(&args[0]);
                let on = parallel(host, false, |state, world| {
                    crate::api_instruments::cvar_get_bool(state, world, name)
                });
                let number = parallel(host, f64::NAN, |state, world| {
                    crate::api_instruments::cvar_get_number(state, world, name)
                });
                let value = read_text(|out| {
                    parallel(host, 0, |state, world| {
                        crate::api_instruments::cvar_get_text(state, world, name, out)
                    })
                });
                let found = crate::api_instruments::value(name).is_some();
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("on", PropertyValue::Bool(on)),
                    ("number", PropertyValue::F64(number)),
                    ("text", PropertyValue::String(value)),
                ])))
            },
        )
        .at(
            "Debug|Console",
            &["cvar_get_bool", "cvar_get_number", "cvar_get_text"],
        ),
        context(
            "set_console_variable",
            IMPURE,
            &[("name", TypeDesc::String), ("value", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let status = self::host(host, ACKEE_ERROR, |state, world| {
                    crate::api_instruments::cvar_set(state, world, text(&args[0]), text(&args[1]))
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Debug|Console", &["cvar_set"]),
        context(
            "console_variables_generation",
            PURE,
            &[],
            Some(TypeDesc::U64),
            |host, _, _| {
                let generation = parallel(host, 0, |state, world| {
                    crate::api_instruments::cvar_generation(state, world)
                });
                Ok(Some(PropertyValue::U64(generation)))
            },
        )
        .at("Debug|Console", &["cvar_generation"]),
        context(
            "register_console_command",
            IMPURE,
            &[
                ("name", TypeDesc::String),
                ("usage", TypeDesc::String),
                ("help", TypeDesc::String),
                ("cheat", TypeDesc::Bool),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let flags = if boolean(&args[3]) {
                    ACKEE_CVAR_CHEAT
                } else {
                    0
                };
                let status = self::host(host, ACKEE_ERROR, |state, world| {
                    crate::api_instruments::console_command_register(
                        state,
                        world,
                        text(&args[0]),
                        text(&args[1]),
                        text(&args[2]),
                        flags,
                    )
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Debug|Console", &["console_command_register"]),
        // The poll an "On Console Command" event makes each tick, for a graph that takes its
        // lines when it chooses.
        context(
            "take_console_command",
            IMPURE,
            &[("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "take_console_command",
                &[("found", TypeDesc::Bool), ("args", TypeDesc::String)],
            )),
            |host, _, args| {
                let name = text(&args[0]);
                let mut found = false;
                let taken = read_text(|out| {
                    let length = self::host(host, -1, |state, world| {
                        crate::api_instruments::console_command_next(state, world, name, out)
                    });
                    found = length >= 0;
                    usize::try_from(length).unwrap_or(0)
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("args", PropertyValue::String(taken)),
                ])))
            },
        )
        .at("Debug|Console", &["console_command_next"]),
        context(
            "console_print",
            IMPURE,
            &[("line", TypeDesc::String)],
            None,
            |host, _, args| {
                self::host(host, (), |state, world| {
                    crate::api_instruments::console_print(state, world, text(&args[0]));
                });
                Ok(None)
            },
        )
        .at("Debug|Console", &["console_print"]),
    ]
}

// ----- Servers (Phases 88c, 88d and 88e) -------------------------------------------------------

fn servers() -> Vec<Native> {
    vec![
        context(
            "set_net_groups",
            IMPURE,
            &[entity(), ("groups", TypeDesc::U64)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let groups = wide(&args[1]);
                let set = self::host(host, false, |state, world| {
                    crate::api_servers::net_set_groups(state, world, who, groups)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Networking|Groups", &["net_set_groups"]),
        context(
            "net_groups",
            PURE,
            &[entity()],
            Some(TypeDesc::U64),
            |host, me, args| {
                let who = target(me, &args[0]);
                let groups = parallel(host, 0, |state, world| {
                    crate::api_servers::net_groups(state, world, who)
                });
                Ok(Some(PropertyValue::U64(groups)))
            },
        )
        .at("Networking|Groups", &["net_groups"]),
        context(
            "set_client_groups",
            IMPURE,
            &[("client", TypeDesc::U32), ("groups", TypeDesc::U64)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (client, groups) = (unsigned(&args[0]), wide(&args[1]));
                let set = self::host(host, false, |state, world| {
                    crate::api_servers::net_set_client_groups(state, world, client, groups)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Networking|Groups", &["net_set_client_groups"]),
        context(
            "set_dormant",
            IMPURE,
            &[entity(), ("dormant", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let dormant = boolean(&args[1]);
                let set = self::host(host, false, |state, world| {
                    crate::api_servers::net_set_dormant(state, world, who, dormant)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Networking|Dormancy", &["net_set_dormant"]),
        context(
            "flush_dormancy",
            IMPURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let flushed = self::host(host, false, |state, world| {
                    crate::api_servers::net_flush_dormancy(state, world, who)
                });
                Ok(Some(PropertyValue::Bool(flushed)))
            },
        )
        .at("Networking|Dormancy", &["net_flush_dormancy"]),
        context(
            "set_spectator",
            IMPURE,
            &[("client", TypeDesc::U32), ("on", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (client, on) = (unsigned(&args[0]), boolean(&args[1]));
                let set = self::host(host, false, |state, world| {
                    crate::api_servers::net_set_spectator(state, world, client, on)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Networking", &["net_set_spectator"]),
        context(
            "start_net_recording",
            IMPURE,
            &[
                ("keyframe_ticks", TypeDesc::U32),
                ("window_ticks", TypeDesc::U32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (keyframes, window) = (unsigned(&args[0]), unsigned(&args[1]));
                let started = self::host(host, false, |state, world| {
                    crate::api_servers::net_record_start(state, world, keyframes, window)
                });
                Ok(Some(PropertyValue::Bool(started)))
            },
        )
        .at("Networking|Replays", &["net_record_start"]),
        context(
            "save_net_recording",
            IMPURE,
            &[("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let saved = self::host(host, false, |state, world| {
                    crate::api_servers::net_record_save(state, world, text(&args[0]))
                });
                Ok(Some(PropertyValue::Bool(saved)))
            },
        )
        .at("Networking|Replays", &["net_record_save"]),
        context(
            "play_net_replay",
            IMPURE,
            &[("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let playing = self::host(host, false, |state, world| {
                    crate::api_servers::net_replay_start(state, world, text(&args[0]))
                });
                Ok(Some(PropertyValue::Bool(playing)))
            },
        )
        .at("Networking|Replays", &["net_replay_start"]),
        context(
            "seek_net_replay",
            IMPURE,
            &[("tick", TypeDesc::U64)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let tick = wide(&args[0]);
                let sought = self::host(host, false, |state, world| {
                    crate::api_servers::net_replay_seek(state, world, tick)
                });
                Ok(Some(PropertyValue::Bool(sought)))
            },
        )
        .at("Networking|Replays", &["net_replay_seek"]),
        context(
            "set_net_replay_speed",
            IMPURE,
            &[("speed", TypeDesc::F32)],
            None,
            |host, _, args| {
                let speed = float(&args[0]);
                self::host(host, (), |state, world| {
                    crate::api_servers::net_replay_set_speed(state, world, speed);
                });
                Ok(None)
            },
        )
        .at("Networking|Replays", &["net_replay_set_speed"]),
        context("stop_net_replay", IMPURE, &[], None, |host, _, _| {
            self::host(host, (), |state, world| {
                crate::api_servers::net_replay_stop(state, world);
            });
            Ok(None)
        })
        .at("Networking|Replays", &["net_replay_stop"]),
        context(
            "net_replay_state",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "net_replay_state",
                &[
                    ("playing", TypeDesc::Bool),
                    ("tick", TypeDesc::U64),
                    ("first", TypeDesc::U64),
                    ("last", TypeDesc::U64),
                    ("keyframes", TypeDesc::U32),
                    ("finished", TypeDesc::Bool),
                ],
            )),
            |host, _, _| {
                let mut out = AckeeReplayState::default();
                let playing = parallel(host, false, |state, world| {
                    crate::api_servers::net_replay_state(
                        state,
                        world,
                        ackee_abi_core::OptOut::to(Some(&mut out)),
                    )
                });
                Ok(Some(results(vec![
                    ("playing", PropertyValue::Bool(playing)),
                    ("tick", PropertyValue::U64(out.tick)),
                    ("first", PropertyValue::U64(out.first)),
                    ("last", PropertyValue::U64(out.last)),
                    ("keyframes", PropertyValue::U32(out.keyframes)),
                    ("finished", PropertyValue::Bool(out.finished)),
                ])))
            },
        )
        .at("Networking|Replays", &["net_replay_state"]),
        context(
            "anti_cheat_violation",
            PURE,
            &[],
            Some(TypeDesc::String),
            |host, _, _| {
                let why = read_text(|out| {
                    parallel(host, 0, |state, world| {
                        crate::api_servers::net_anti_cheat_violation(state, world, out)
                    })
                });
                Ok(Some(PropertyValue::String(why)))
            },
        )
        .at("Networking", &["net_anti_cheat_violation"]),
    ]
}

// ----- Game rules (Phases 87a-87f) -------------------------------------------------------------

fn strings(value: &PropertyValue) -> Vec<String> {
    match value {
        PropertyValue::Array(items) => items.iter().map(|v| text(v).to_owned()).collect(),
        _ => Vec::new(),
    }
}

fn entity_out(entity: AckeeEntity) -> PropertyValue {
    PropertyValue::Entity(crate::from_abi_entity(entity).to_bits())
}

fn signed(value: &PropertyValue) -> i64 {
    match value {
        PropertyValue::I64(v) => *v,
        PropertyValue::I32(v) => i64::from(*v),
        _ => 0,
    }
}

fn game_rules() -> Vec<Native> {
    let mut natives = state_graphs();
    natives.extend(abilities());
    natives.extend(cameras());
    natives.extend(match_rules());
    natives.extend(records());
    natives
}

fn state_graphs() -> Vec<Native> {
    vec![
        context(
            "start_state_machine",
            IMPURE,
            &[entity(), ("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, path) = (target(me, &args[0]), text(&args[1]));
                let started = self::host(host, false, |state, world| {
                    crate::api_game_rules::state_machine_start(state, world, who, path)
                });
                Ok(Some(PropertyValue::Bool(started)))
            },
        )
        .at("Behaviour|States", &["state_machine_start"]),
        context(
            "send_state_event",
            IMPURE,
            &[entity(), ("event", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, event) = (target(me, &args[0]), text(&args[1]));
                let sent = own(host, who, false, |state, world| {
                    crate::api_game_rules::state_machine_send(state, world, who, event)
                });
                Ok(Some(PropertyValue::Bool(sent)))
            },
        )
        .at("Behaviour|States", &["state_machine_send"]),
        context(
            "current_state",
            PURE,
            &[entity()],
            Some(TypeDesc::String),
            |host, me, args| {
                let who = target(me, &args[0]);
                let current = read_text(|out| {
                    own(host, who, 0, |state, world| {
                        crate::api_game_rules::state_machine_state(state, world, who, out)
                    })
                });
                Ok(Some(PropertyValue::String(current)))
            },
        )
        .at("Behaviour|States", &["state_machine_state"]),
    ]
}

fn abilities() -> Vec<Native> {
    vec![
        context(
            "grant_ability",
            IMPURE,
            &[entity(), ("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, path) = (target(me, &args[0]), text(&args[1]));
                let granted = self::host(host, false, |state, world| {
                    crate::api_game_rules::ability_grant(state, world, who, path)
                });
                Ok(Some(PropertyValue::Bool(granted)))
            },
        )
        .at("Gameplay|Abilities", &["ability_grant"]),
        context(
            "revoke_ability",
            IMPURE,
            &[entity(), ("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, path) = (target(me, &args[0]), text(&args[1]));
                let revoked = own(host, who, false, |state, world| {
                    crate::api_game_rules::ability_revoke(state, world, who, path)
                });
                Ok(Some(PropertyValue::Bool(revoked)))
            },
        )
        .at("Gameplay|Abilities", &["ability_revoke"]),
        context(
            "activate_ability",
            IMPURE,
            &[
                entity(),
                ("path", TypeDesc::String),
                ("predicted", TypeDesc::Bool),
            ],
            Some(crate::natives::outputs_struct(
                "activate_ability",
                &[("result", TypeDesc::I32), ("id", TypeDesc::U64)],
            )),
            |host, me, args| {
                let (who, path, predicted) =
                    (target(me, &args[0]), text(&args[1]), boolean(&args[2]));
                let mut id = 0u64;
                let result = self::host(host, ACKEE_ABILITY_REFUSED, |state, world| {
                    crate::api_game_rules::ability_activate(
                        state,
                        world,
                        who,
                        path,
                        predicted,
                        ackee_abi_core::OptOut::to(Some(&mut id)),
                    )
                });
                Ok(Some(results(vec![
                    ("result", PropertyValue::I32(result)),
                    ("id", PropertyValue::U64(id)),
                ])))
            },
        )
        .at("Gameplay|Abilities", &["ability_activate"]),
        context(
            "cancel_ability",
            IMPURE,
            &[entity(), ("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, path) = (target(me, &args[0]), text(&args[1]));
                let cancelled = own(host, who, false, |state, world| {
                    crate::api_game_rules::ability_cancel(state, world, who, path)
                });
                Ok(Some(PropertyValue::Bool(cancelled)))
            },
        )
        .at("Gameplay|Abilities", &["ability_cancel"]),
        context(
            "ability_active",
            PURE,
            &[entity(), ("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, path) = (target(me, &args[0]), text(&args[1]));
                let active = own(host, who, false, |state, world| {
                    crate::api_game_rules::ability_active(state, world, who, path)
                });
                Ok(Some(PropertyValue::Bool(active)))
            },
        )
        .at("Gameplay|Abilities", &["ability_active"]),
        context(
            "send_ability_event",
            IMPURE,
            &[entity(), ("event", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, event) = (target(me, &args[0]), text(&args[1]));
                let sent = self::host(host, false, |state, world| {
                    crate::api_game_rules::ability_event(state, world, who, event)
                });
                Ok(Some(PropertyValue::Bool(sent)))
            },
        )
        .at("Gameplay|Abilities", &["ability_event"]),
        context(
            "finish_ability_task",
            IMPURE,
            &[
                entity(),
                ("name", TypeDesc::String),
                ("succeeded", TypeDesc::Bool),
            ],
            Some(TypeDesc::U32),
            |host, me, args| {
                let (who, name, succeeded) =
                    (target(me, &args[0]), text(&args[1]), boolean(&args[2]));
                let finished = self::host(host, 0, |state, world| {
                    crate::api_game_rules::ability_finish_task(state, world, who, name, succeeded)
                });
                Ok(Some(PropertyValue::U32(finished)))
            },
        )
        .at("Gameplay|Abilities", &["ability_finish_task"]),
        context(
            "take_ability_cue",
            IMPURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "take_ability_cue",
                &[
                    ("found", TypeDesc::Bool),
                    ("ability", TypeDesc::String),
                    ("serial", TypeDesc::U32),
                    ("cue", TypeDesc::String),
                    ("predicted", TypeDesc::Bool),
                ],
            )),
            |host, me, args| {
                let who = target(me, &args[0]);
                let mut buffer = vec![0u8; 64];
                let (cue, length) = loop {
                    let mut cue = AckeeCue::default();
                    let length = self::host(host, -1, |state, world| {
                        crate::api_game_rules::ability_cue_next(
                            state,
                            world,
                            who,
                            ackee_abi_core::OptOut::to(Some(&mut cue)),
                            ackee_abi_core::TextOut::to(&mut buffer),
                        )
                    });
                    match usize::try_from(length) {
                        Ok(length) if length > buffer.len() => buffer.resize(length, 0),
                        Ok(length) => break (Some(cue), length),
                        Err(_) => break (None, 0),
                    }
                };
                let split = cue.map_or(0, |c| (c.ability_length as usize).min(length));
                let piece = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(cue.is_some())),
                    ("ability", PropertyValue::String(piece(&buffer[..split]))),
                    ("serial", PropertyValue::U32(cue.map_or(0, |c| c.serial))),
                    ("cue", PropertyValue::String(piece(&buffer[split..length]))),
                    (
                        "predicted",
                        PropertyValue::Bool(cue.is_some_and(|c| c.predicted)),
                    ),
                ])))
            },
        )
        .at("Gameplay|Abilities", &["ability_cue_next"]),
    ]
}

fn cameras() -> Vec<Native> {
    vec![
        context(
            "set_view_target",
            IMPURE,
            &[
                ("camera", TypeDesc::Entity),
                ("rig", TypeDesc::Entity),
                ("seconds", TypeDesc::F32),
                ("curve", TypeDesc::U32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (camera, rig) = (target(me, &args[0]), target(me, &args[1]));
                let (seconds, curve) = (float(&args[2]), unsigned(&args[3]));
                let set = self::host(host, false, |state, world| {
                    crate::api_game_rules::camera_view_target(
                        state, world, camera, rig, seconds, curve,
                    )
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Camera", &["camera_view_target"]),
        context(
            "shake_camera",
            IMPURE,
            &[
                ("duration", TypeDesc::F32),
                ("frequency", TypeDesc::F32),
                ("position", TypeDesc::Vec3),
                ("rotation", TypeDesc::Vec3),
                ("blend_out", TypeDesc::F32),
                ("seed", TypeDesc::U32),
                ("scale", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let shake = AckeeShake {
                    struct_size: size_of::<AckeeShake>() as u32,
                    duration: float(&args[0]),
                    frequency: float(&args[1]),
                    position: v3(&args[2]),
                    rotation: v3(&args[3]),
                    blend_out: float(&args[4]),
                    seed: unsigned(&args[5]),
                };
                let scale = float(&args[6]);
                let shaken = self::host(host, false, |state, world| {
                    crate::api_game_rules::camera_shake(state, world, shake, scale)
                });
                Ok(Some(PropertyValue::Bool(shaken)))
            },
        )
        .at("Camera", &["camera_shake"]),
        context(
            "add_camera_modifier",
            IMPURE,
            &[
                ("fov", TypeDesc::F32),
                ("offset", TypeDesc::Vec3),
                ("duration", TypeDesc::F32),
                ("blend_in", TypeDesc::F32),
                ("blend_out", TypeDesc::F32),
            ],
            Some(TypeDesc::U64),
            |host, _, args| {
                let modifier = AckeeCameraModifier {
                    struct_size: size_of::<AckeeCameraModifier>() as u32,
                    fov: float(&args[0]),
                    offset: v3(&args[1]),
                    duration: float(&args[2]),
                    blend_in: float(&args[3]),
                    blend_out: float(&args[4]),
                };
                let id = self::host(host, 0, |state, world| {
                    crate::api_game_rules::camera_modifier_add(state, world, modifier)
                });
                Ok(Some(PropertyValue::U64(id)))
            },
        )
        .at("Camera", &["camera_modifier_add"]),
        context(
            "remove_camera_modifier",
            IMPURE,
            &[("id", TypeDesc::U64)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let id = wide(&args[0]);
                let removed = self::host(host, false, |state, world| {
                    crate::api_game_rules::camera_modifier_remove(state, world, id)
                });
                Ok(Some(PropertyValue::Bool(removed)))
            },
        )
        .at("Camera", &["camera_modifier_remove"]),
        context(
            "turn_camera_rig",
            IMPURE,
            &[
                ("rig", TypeDesc::Entity),
                ("yaw", TypeDesc::F32),
                ("pitch", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let rig = target(me, &args[0]);
                let (yaw, pitch) = (float(&args[1]), float(&args[2]));
                let turned = own(host, rig, false, |state, world| {
                    crate::api_game_rules::camera_rig_turn(state, world, rig, yaw, pitch)
                });
                Ok(Some(PropertyValue::Bool(turned)))
            },
        )
        .at("Camera", &["camera_rig_turn"]),
    ]
}

fn match_rules() -> Vec<Native> {
    vec![
        context(
            "join_match",
            IMPURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::U32),
            |host, _, args| {
                let name = text(&args[0]);
                let id = self::host(host, ACKEE_RULES_NO_PLAYER, |state, world| {
                    crate::api_game_rules::rules_join(state, world, name)
                });
                Ok(Some(PropertyValue::U32(id)))
            },
        )
        .at("Game|Rules", &["rules_join"]),
        context(
            "match_player",
            PURE,
            &[("player", TypeDesc::U32)],
            Some(crate::natives::outputs_struct(
                "match_player",
                &[
                    ("found", TypeDesc::Bool),
                    ("name", TypeDesc::String),
                    ("has_team", TypeDesc::Bool),
                    ("team", TypeDesc::String),
                    ("score", TypeDesc::I32),
                    ("kills", TypeDesc::U32),
                    ("deaths", TypeDesc::U32),
                    ("alive", TypeDesc::Bool),
                    ("respawn_in", TypeDesc::F32),
                ],
            )),
            |host, _, args| {
                let player = unsigned(&args[0]);
                let (mut name, mut team) = (vec![0u8; 64], vec![0u8; 64]);
                let (found, out) = loop {
                    let mut out = AckeePlayerState::default();
                    let found = parallel(host, false, |state, world| {
                        crate::api_game_rules::rules_player(
                            state,
                            world,
                            player,
                            ackee_abi_core::SizedOut::to(&mut out),
                            ackee_abi_core::TextOut::to(&mut name),
                            ackee_abi_core::TextOut::to(&mut team),
                        )
                    });
                    let (n, t) = (out.name_length as usize, out.team_length as usize);
                    if found && (n > name.len() || t > team.len()) {
                        name.resize(n.max(name.len()), 0);
                        team.resize(t.max(team.len()), 0);
                        continue;
                    }
                    break (found, out);
                };
                let piece = |bytes: &[u8], length: u32| {
                    String::from_utf8_lossy(&bytes[..(length as usize).min(bytes.len())])
                        .into_owned()
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("name", PropertyValue::String(piece(&name, out.name_length))),
                    ("has_team", PropertyValue::Bool(out.has_team)),
                    ("team", PropertyValue::String(piece(&team, out.team_length))),
                    ("score", PropertyValue::I32(out.score)),
                    ("kills", PropertyValue::U32(out.kills)),
                    ("deaths", PropertyValue::U32(out.deaths)),
                    ("alive", PropertyValue::Bool(out.alive)),
                    ("respawn_in", PropertyValue::F32(out.respawn_in)),
                ])))
            },
        )
        .at("Game|Rules", &["rules_player"]),
        context(
            "add_score",
            IMPURE,
            &[("player", TypeDesc::U32), ("points", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (player, points) = (unsigned(&args[0]), int(&args[1]));
                let counted = self::host(host, false, |state, world| {
                    crate::api_game_rules::rules_score(state, world, player, points)
                });
                Ok(Some(PropertyValue::Bool(counted)))
            },
        )
        .at("Game|Rules", &["rules_score"]),
        context(
            "player_killed",
            IMPURE,
            &[("victim", TypeDesc::U32), ("by", TypeDesc::I64)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (victim, by) = (unsigned(&args[0]), signed(&args[1]));
                let counted = self::host(host, false, |state, world| {
                    crate::api_game_rules::rules_killed(state, world, victim, by)
                });
                Ok(Some(PropertyValue::Bool(counted)))
            },
        )
        .at("Game|Rules", &["rules_killed"]),
        context(
            "match_phase",
            PURE,
            &[],
            Some(TypeDesc::U32),
            |host, _, _| {
                let phase = parallel(host, ACKEE_MATCH_NONE, crate::api_game_rules::rules_phase);
                Ok(Some(PropertyValue::U32(phase)))
            },
        )
        .at("Game|Rules", &["rules_phase"]),
        context(
            "possess",
            IMPURE,
            &[("player", TypeDesc::U32), ("pawn", TypeDesc::Entity)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (player, pawn) = (unsigned(&args[0]), target(me, &args[1]));
                let possessed = self::host(host, false, |state, world| {
                    crate::api_game_rules::pawn_possess(state, world, player, pawn)
                });
                Ok(Some(PropertyValue::Bool(possessed)))
            },
        )
        .at("Game|Rules", &["pawn_possess"]),
        context(
            "pawn_of",
            PURE,
            &[("player", TypeDesc::U32)],
            Some(TypeDesc::Entity),
            |host, _, args| {
                let player = unsigned(&args[0]);
                let pawn = parallel(host, AckeeEntity::default(), |state, world| {
                    crate::api_game_rules::pawn_of(state, world, player)
                });
                Ok(Some(entity_out(pawn)))
            },
        )
        .at("Game|Rules", &["pawn_of"]),
        context(
            "set_persisted",
            IMPURE,
            &[
                ("name", TypeDesc::String),
                ("kind", TypeDesc::U32),
                ("boolean", TypeDesc::Bool),
                ("integer", TypeDesc::I64),
                ("number", TypeDesc::F64),
                ("text", TypeDesc::String),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[0]);
                let value = AckeePersistValue {
                    kind: unsigned(&args[1]),
                    boolean: boolean(&args[2]),
                    integer: signed(&args[3]),
                    number: number(&args[4]),
                };
                let words = text(&args[5]);
                let kept = self::host(host, false, |state, world| {
                    crate::api_game_rules::persist_set(state, world, name, value, words)
                });
                Ok(Some(PropertyValue::Bool(kept)))
            },
        )
        .at("Game|Rules", &["persist_set"]),
        context(
            "persisted",
            PURE,
            &[("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "persisted",
                &[
                    ("found", TypeDesc::Bool),
                    ("kind", TypeDesc::U32),
                    ("boolean", TypeDesc::Bool),
                    ("integer", TypeDesc::I64),
                    ("number", TypeDesc::F64),
                    ("text", TypeDesc::String),
                ],
            )),
            |host, _, args| {
                let name = text(&args[0]);
                let mut value = AckeePersistValue::default();
                let mut found = true;
                let words = read_text(|out| {
                    let length = parallel(host, -1, |state, world| {
                        crate::api_game_rules::persist_get(
                            state,
                            world,
                            name,
                            ackee_abi_core::OptOut::to(Some(&mut value)),
                            out,
                        )
                    });
                    found = length >= 0;
                    usize::try_from(length).unwrap_or(0)
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("kind", PropertyValue::U32(value.kind)),
                    ("boolean", PropertyValue::Bool(value.boolean)),
                    ("integer", PropertyValue::I64(value.integer)),
                    ("number", PropertyValue::F64(value.number)),
                    ("text", PropertyValue::String(words)),
                ])))
            },
        )
        .at("Game|Rules", &["persist_get"]),
    ]
}

fn records() -> Vec<Native> {
    let texts = || TypeDesc::Array(Box::new(TypeDesc::String));
    vec![
        context(
            "save_record",
            IMPURE,
            &[
                ("schema", TypeDesc::String),
                ("slot", TypeDesc::String),
                ("names", texts()),
                ("values", texts()),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (schema, slot) = (text(&args[0]), text(&args[1]));
                let (names, values) = (strings(&args[2]), strings(&args[3]));
                let saved = self::host(host, false, |state, world| {
                    crate::api_game_rules::save_record_texts(
                        state, world, schema, slot, &names, &values,
                    )
                });
                Ok(Some(PropertyValue::Bool(saved)))
            },
        )
        .at("Game|Saves", &["record_save"]),
        context(
            "load_record",
            IMPURE,
            &[("schema", TypeDesc::String), ("slot", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "load_record",
                &[
                    ("found", TypeDesc::Bool),
                    ("written_at", TypeDesc::U32),
                    ("names", TypeDesc::Array(Box::new(TypeDesc::String))),
                    ("values", TypeDesc::Array(Box::new(TypeDesc::String))),
                ],
            )),
            |host, _, args| {
                let (schema, slot) = (text(&args[0]), text(&args[1]));
                let record = self::host(host, None, |state, world| {
                    crate::api_game_rules::load_record_values(state, world, schema, slot)
                });
                let (mut names, mut values) = (Vec::new(), Vec::new());
                for (name, value) in record.iter().flat_map(|r| &r.fields) {
                    names.push(PropertyValue::String(name.clone()));
                    values.push(PropertyValue::String(
                        crate::api_game_rules::record_value_text(value),
                    ));
                }
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(record.is_some())),
                    (
                        "written_at",
                        PropertyValue::U32(record.as_ref().map_or(0, |r| r.written_at)),
                    ),
                    ("names", PropertyValue::Array(names)),
                    ("values", PropertyValue::Array(values)),
                ])))
            },
        )
        .at("Game|Saves", &["record_load"]),
    ]
}

// ----- The mix desk (Phase 83) ----------------------------------------------------------------

/// A middleware node's object: the entity pin (0 the caller's) when `on_entity`, else none.
fn middleware_object(
    me: ackee_ecs::Entity,
    on_entity: &PropertyValue,
    entity: &PropertyValue,
) -> AckeeEntity {
    if boolean(on_entity) {
        target(me, entity)
    } else {
        AckeeEntity::default()
    }
}

fn mix_desk() -> Vec<Native> {
    vec![
        context(
            "set_control_bus",
            IMPURE,
            &[("name", TypeDesc::String), ("value", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (name, value) = (text(&args[0]), float(&args[1]));
                let set = self::host(host, false, |state, world| {
                    crate::api_mix_desk::audio_control_set(state, world, name, value)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Audio|Controls", &["audio_control_set"]),
        context(
            "gate_control_bus",
            IMPURE,
            &[("name", TypeDesc::String), ("on", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (name, on) = (text(&args[0]), boolean(&args[1]));
                let gated = self::host(host, false, |state, world| {
                    crate::api_mix_desk::audio_control_gate(state, world, name, on)
                });
                Ok(Some(PropertyValue::Bool(gated)))
            },
        )
        .at("Audio|Controls", &["audio_control_gate"]),
        context(
            "control_bus_value",
            PURE,
            &[("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "control_bus_value",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F32)],
            )),
            |host, _, args| {
                let name = text(&args[0]);
                let value = parallel(host, f32::NAN, |state, world| {
                    crate::api_mix_desk::audio_control_get(state, world, name)
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(!value.is_nan())),
                    (
                        "value",
                        PropertyValue::F32(if value.is_nan() { 0.0 } else { value }),
                    ),
                ])))
            },
        )
        .at("Audio|Controls", &["audio_control_get"]),
        context(
            "play_on_beat",
            IMPURE,
            &[
                ("bus", TypeDesc::U32),
                ("path", TypeDesc::Asset),
                ("volume", TypeDesc::F32),
                ("quantize", TypeDesc::U32),
            ],
            Some(TypeDesc::U32),
            |host, _, args| {
                let (bus, path) = (unsigned(&args[0]), text(&args[1]));
                let (volume, quantize) = (float(&args[2]), unsigned(&args[3]));
                let sound = self::host(host, 0, |state, world| {
                    crate::api_mix_desk::sound_play_quantized(
                        state, world, bus, path, volume, quantize,
                    )
                });
                Ok(Some(PropertyValue::U32(sound)))
            },
        )
        .at("Audio|Music", &["sound_play_quantized"]),
        context(
            "set_sound_shape",
            IMPURE,
            &[
                ("sound", TypeDesc::U32),
                ("kind", TypeDesc::U32),
                ("radius", TypeDesc::F32),
                ("half_height", TypeDesc::F32),
                ("half_extents", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("forward", TypeDesc::Vec3),
                ("inner_degrees", TypeDesc::F32),
                ("outer_degrees", TypeDesc::F32),
                ("outer_gain", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let sound = unsigned(&args[0]);
                let shape = AckeeSoundShape {
                    struct_size: size_of::<AckeeSoundShape>() as u32,
                    kind: unsigned(&args[1]),
                    radius: float(&args[2]),
                    half_height: float(&args[3]),
                    half_extents: v3(&args[4]),
                    rotation: quat(&args[5]),
                    forward: v3(&args[6]),
                    inner_degrees: float(&args[7]),
                    outer_degrees: float(&args[8]),
                    outer_gain: float(&args[9]),
                };
                let set = self::host(host, false, |state, world| {
                    crate::api_mix_desk::sound_shape_set(state, world, sound, shape)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Audio|Loops", &["sound_shape_set"]),
        context(
            "find_audio_curve",
            PURE,
            &[("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "find_audio_curve",
                &[("found", TypeDesc::Bool), ("rolloff", TypeDesc::U32)],
            )),
            |_, _, args| {
                let curve = crate::api_mix_desk::audio_curve_find(text(&args[0]));
                let rolloff = u32::try_from(curve).map_or(0, |c| ACKEE_ROLLOFF_CURVE_BASE + c);
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(curve >= 0)),
                    ("rolloff", PropertyValue::U32(rolloff)),
                ])))
            },
        )
        .at("Audio|Positional", &["audio_curve_find"]),
        context(
            "set_headphones",
            IMPURE,
            &[("on", TypeDesc::Bool)],
            None,
            |host, _, args| {
                let on = boolean(&args[0]);
                self::host(host, (), |state, world| {
                    crate::api_mix_desk::audio_hrtf_set(state, world, on)
                });
                Ok(None)
            },
        )
        .at("Audio|Buses", &["audio_hrtf_set"]),
        context(
            "headphones",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let on = parallel(host, false, crate::api_mix_desk::audio_hrtf_get);
                Ok(Some(PropertyValue::Bool(on)))
            },
        )
        .at("Audio|Buses", &["audio_hrtf_get"]),
        context(
            "post_middleware_event",
            IMPURE,
            &[
                ("event", TypeDesc::String),
                ("on_entity", TypeDesc::Bool),
                entity(),
            ],
            Some(TypeDesc::U32),
            |host, me, args| {
                let event = text(&args[0]);
                let object = middleware_object(me, &args[1], &args[2]);
                let id = self::host(host, 0, |state, world| {
                    crate::api_mix_desk::audio_middleware_post(state, world, event, object)
                });
                Ok(Some(PropertyValue::U32(id)))
            },
        )
        .at("Audio|Middleware", &["audio_middleware_post"]),
        context(
            "stop_middleware_event",
            IMPURE,
            &[("playing", TypeDesc::U32), ("fade", TypeDesc::F32)],
            None,
            |host, _, args| {
                let (playing, fade) = (unsigned(&args[0]), float(&args[1]));
                self::host(host, (), |state, world| {
                    crate::api_mix_desk::audio_middleware_stop(state, world, playing, fade)
                });
                Ok(None)
            },
        )
        .at("Audio|Middleware", &["audio_middleware_stop"]),
        context(
            "set_middleware_parameter",
            IMPURE,
            &[
                ("name", TypeDesc::String),
                ("value", TypeDesc::F32),
                ("on_entity", TypeDesc::Bool),
                entity(),
            ],
            None,
            |host, me, args| {
                let (name, value) = (text(&args[0]), float(&args[1]));
                let object = middleware_object(me, &args[2], &args[3]);
                self::host(host, (), |state, world| {
                    crate::api_mix_desk::audio_middleware_parameter(
                        state, world, name, value, object,
                    )
                });
                Ok(None)
            },
        )
        .at("Audio|Middleware", &["audio_middleware_parameter"]),
    ]
}

// ----- Splines (Phase 78b) ----------------------------------------------------------------------

fn splines() -> Vec<Native> {
    vec![
        context(
            "spline_at_distance",
            PURE,
            &[entity(), ("distance", TypeDesc::F32)],
            Some(crate::natives::outputs_struct(
                "spline_at_distance",
                &[
                    ("found", TypeDesc::Bool),
                    ("position", TypeDesc::Vec3),
                    ("forward", TypeDesc::Vec3),
                    ("right", TypeDesc::Vec3),
                    ("up", TypeDesc::Vec3),
                ],
            )),
            |host, me, args| {
                let (who, distance) = (target(me, &args[0]), float(&args[1]));
                let mut frame = AckeeSplineFrame::default();
                let found = parallel(host, false, |state, world| {
                    crate::api_splines::spline_sample(
                        state,
                        world,
                        who,
                        distance,
                        ackee_abi_core::OptOut::to(Some(&mut frame)),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("position", out_v3(frame.position)),
                    ("forward", out_v3(frame.forward)),
                    ("right", out_v3(frame.right)),
                    ("up", out_v3(frame.up)),
                ])))
            },
        )
        .at("World|Splines", &["spline_sample"]),
        context(
            "spline_length",
            PURE,
            &[entity()],
            Some(TypeDesc::F32),
            |host, me, args| {
                let who = target(me, &args[0]);
                let length = parallel(host, -1.0, |state, world| {
                    crate::api_splines::spline_length(state, world, who)
                });
                Ok(Some(PropertyValue::F32(length)))
            },
        )
        .at("World|Splines", &["spline_length"]),
        context(
            "nearest_on_spline",
            PURE,
            &[entity(), ("point", TypeDesc::Vec3)],
            Some(TypeDesc::F32),
            |host, me, args| {
                let (who, point) = (target(me, &args[0]), v3(&args[1]));
                let distance = parallel(host, -1.0, |state, world| {
                    crate::api_splines::spline_nearest(state, world, who, point)
                });
                Ok(Some(PropertyValue::F32(distance)))
            },
        )
        .at("World|Splines", &["spline_nearest"]),
    ]
}

// ----- Animators (Phase 80) -------------------------------------------------------------------

fn animators() -> Vec<Native> {
    vec![
        context(
            "animation_curve",
            PURE,
            &[entity(), ("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "animation_curve",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F32)],
            )),
            |host, me, args| {
                let (who, name) = (target(me, &args[0]), text(&args[1]));
                let mut value = 0.0f32;
                let found = parallel(host, false, |state, world| {
                    crate::api_animators::animation_curve(
                        state,
                        world,
                        who,
                        name,
                        ackee_abi_core::OptOut::to(Some(&mut value)),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", PropertyValue::F32(value)),
                ])))
            },
        )
        .at("Animation|Clips", &["animation_curve"]),
        context(
            "notify_state_active",
            PURE,
            &[entity(), ("state", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, notify) = (target(me, &args[0]), text(&args[1]));
                let open = parallel(host, false, |state, world| {
                    crate::api_animators::animation_notify_active(state, world, who, notify)
                });
                Ok(Some(PropertyValue::Bool(open)))
            },
        )
        .at("Animation|Clips", &["animation_notify_active"]),
        context(
            "has_clip",
            PURE,
            &[entity(), ("clip", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, clip) = (target(me, &args[0]), text(&args[1]));
                let has = parallel(host, false, |state, world| {
                    crate::api_animators::animation_has_clip(state, world, who, clip)
                });
                Ok(Some(PropertyValue::Bool(has)))
            },
        )
        .at("Animation|Clips", &["animation_has_clip"]),
        context(
            "link_animation_layer",
            IMPURE,
            &[entity(), ("layer", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, layer) = (target(me, &args[0]), text(&args[1]));
                let status = own(host, who, ACKEE_ERROR, |state, world| {
                    crate::api_animators::animation_link_layer(state, world, who, layer)
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Animation|Layers", &["animation_link_layer"]),
        context(
            "unlink_animation_layer",
            IMPURE,
            &[entity(), ("layer", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, layer) = (target(me, &args[0]), text(&args[1]));
                let status = own(host, who, ACKEE_ERROR, |state, world| {
                    crate::api_animators::animation_unlink_layer(state, world, who, layer)
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Animation|Layers", &["animation_unlink_layer"]),
        context(
            "set_warp_target",
            IMPURE,
            &[
                entity(),
                ("name", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (name, position, seconds) = (text(&args[1]), v3(&args[2]), float(&args[3]));
                let status = own(host, who, ACKEE_ERROR, |state, world| {
                    crate::api_animators::animation_warp_target(
                        state, world, who, name, position, seconds,
                    )
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Animation|Root Motion", &["animation_warp_target"]),
        context(
            "clear_warp",
            IMPURE,
            &[entity(), ("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, name) = (target(me, &args[0]), text(&args[1]));
                let status = own(host, who, ACKEE_ERROR, |state, world| {
                    crate::api_animators::animation_clear_warp(state, world, who, name)
                });
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Animation|Root Motion", &["animation_clear_warp"]),
        context(
            "motion_match_state",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "motion_match_state",
                &[
                    ("found", TypeDesc::Bool),
                    ("clip", TypeDesc::String),
                    ("time", TypeDesc::F32),
                    ("cost", TypeDesc::F32),
                    ("searched", TypeDesc::Bool),
                    ("switched", TypeDesc::Bool),
                ],
            )),
            |host, me, args| {
                let who = target(me, &args[0]);
                let mut choice = AckeeMatchState::default();
                let mut found = false;
                let clip = read_text(|out| {
                    found = own(host, who, false, |state, world| {
                        crate::api_animators::animation_match_state(
                            state,
                            world,
                            who,
                            ackee_abi_core::OptOut::to(Some(&mut choice)),
                            out,
                        )
                    });
                    if found {
                        choice.clip_length as usize
                    } else {
                        0
                    }
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("clip", PropertyValue::String(clip)),
                    ("time", PropertyValue::F32(choice.time)),
                    ("cost", PropertyValue::F32(choice.cost)),
                    ("searched", PropertyValue::Bool(choice.searched)),
                    ("switched", PropertyValue::Bool(choice.switched)),
                ])))
            },
        )
        .at("Animation|Motion Matching", &["animation_match_state"]),
    ]
}

// ----- Procedural volumes (Phases 79c and 79d) --------------------------------------------------

fn ints(value: &PropertyValue) -> Vec<i32> {
    match value {
        PropertyValue::Array(items) => items.iter().map(int).collect(),
        _ => Vec::new(),
    }
}

fn procedural() -> Vec<Native> {
    vec![
        context(
            "procedural_cells",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "procedural_cells",
                &[
                    ("xs", TypeDesc::Array(Box::new(TypeDesc::I32))),
                    ("zs", TypeDesc::Array(Box::new(TypeDesc::I32))),
                    ("hashes", TypeDesc::Array(Box::new(TypeDesc::U64))),
                ],
            )),
            |host, me, args| {
                let who = target(me, &args[0]);
                let mut cells: Vec<AckeeProceduralCell> = Vec::new();
                loop {
                    let count = parallel(host, 0, |state, world| {
                        crate::api_procedural::procedural_cells(
                            state,
                            world,
                            who,
                            ackee_abi_core::SliceOut::to(&mut cells),
                        )
                    }) as usize;
                    if count <= cells.len() {
                        cells.truncate(count);
                        break;
                    }
                    cells.resize(count, AckeeProceduralCell::default());
                }
                let xs = cells.iter().map(|c| PropertyValue::I32(c.cell.x)).collect();
                let zs = cells.iter().map(|c| PropertyValue::I32(c.cell.z)).collect();
                let hashes = cells.iter().map(|c| PropertyValue::U64(c.hash)).collect();
                Ok(Some(results(vec![
                    ("xs", PropertyValue::Array(xs)),
                    ("zs", PropertyValue::Array(zs)),
                    ("hashes", PropertyValue::Array(hashes)),
                ])))
            },
        )
        .at("World|Procedural", &["procedural_cells"]),
        context(
            "request_procedural_cells",
            IMPURE,
            &[
                entity(),
                ("xs", TypeDesc::Array(Box::new(TypeDesc::I32))),
                ("zs", TypeDesc::Array(Box::new(TypeDesc::I32))),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (xs, zs) = (ints(&args[1]), ints(&args[2]));
                if xs.len() != zs.len() {
                    return Ok(Some(PropertyValue::Bool(false)));
                }
                let cells: Vec<AckeeCellXZ> = xs
                    .into_iter()
                    .zip(zs)
                    .map(|(x, z)| AckeeCellXZ { x, z })
                    .collect();
                let set = self::host(host, false, |state, world| {
                    crate::api_procedural::procedural_request_cells(state, world, who, &cells)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("World|Procedural", &["procedural_request_cells"]),
        context(
            "follow_streaming_sources",
            IMPURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let set = self::host(host, false, |state, world| {
                    crate::api_procedural::procedural_follow_sources(state, world, who)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("World|Procedural", &["procedural_follow_sources"]),
        context(
            "procedural_instances_near",
            PURE,
            &[
                entity(),
                ("center", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
            ],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (center, radius) = (v3(&args[1]), float(&args[2]));
                let mut found: Vec<AckeeEntity> = Vec::new();
                loop {
                    let count = parallel(host, 0, |state, world| {
                        crate::api_procedural::procedural_instances_near(
                            state,
                            world,
                            who,
                            center,
                            radius,
                            ackee_abi_core::SliceOut::to(&mut found),
                        )
                    }) as usize;
                    if count <= found.len() {
                        found.truncate(count);
                        break;
                    }
                    found.resize(count, AckeeEntity::default());
                }
                Ok(Some(PropertyValue::Array(
                    found.into_iter().map(entity_out).collect(),
                )))
            },
        )
        .at("World|Procedural", &["procedural_instances_near"]),
        context(
            "procedural_point_key",
            PURE,
            &[entity()],
            Some(TypeDesc::U64),
            |host, me, args| {
                let who = target(me, &args[0]);
                let key = parallel(host, 0, |state, world| {
                    crate::api_procedural::procedural_point_key(state, world, who)
                });
                Ok(Some(PropertyValue::U64(key)))
            },
        )
        .at("World|Procedural", &["procedural_point_key"]),
        context(
            "remove_procedural_instance",
            IMPURE,
            &[entity(), ("key", TypeDesc::U64)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (who, key) = (target(me, &args[0]), wide(&args[1]));
                let removed = self::host(host, false, |state, world| {
                    crate::api_procedural::procedural_remove(state, world, who, key)
                });
                Ok(Some(PropertyValue::Bool(removed)))
            },
        )
        .at("World|Procedural", &["procedural_remove"]),
    ]
}

// ----- Spawning with values (Phase 91) ----------------------------------------------------------

fn spawn_with() -> Vec<Native> {
    vec![
        context(
            "spawn_prefab_with",
            IMPURE,
            &[
                ("path", TypeDesc::Asset),
                ("position", TypeDesc::Vec3),
                ("components", TypeDesc::Array(Box::new(TypeDesc::String))),
                ("fields", TypeDesc::Array(Box::new(TypeDesc::String))),
                ("values", TypeDesc::Array(Box::new(TypeDesc::String))),
            ],
            Some(TypeDesc::Entity),
            |host, _, args| {
                let path = text(&args[0]);
                let position = v3(&args[1]);
                let (components, fields, values) =
                    (strings(&args[2]), strings(&args[3]), strings(&args[4]));
                let transform = AckeeTransform {
                    translation: position,
                    rotation: AckeeQuat {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                        w: 1.0,
                    },
                    scale: AckeeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                };
                let spawned = self::host(host, AckeeEntity::default(), |state, world| {
                    let Some(overrides) = state.script_host().and_then(|script_host| {
                        crate::api_spawn_with::overrides_from_text(
                            script_host,
                            &components,
                            &fields,
                            &values,
                        )
                    }) else {
                        return AckeeEntity::default();
                    };
                    crate::api_spawn_with::spawn_with(world, path, Some(transform), overrides)
                });
                Ok(Some(entity_out(spawned)))
            },
        )
        .at("Entities", &["prefab_spawn_with"]),
    ]
}

// ----- Cinematics (Phase 81) --------------------------------------------------------------------

/// A sequence's handle from a pin: the `u32` the sequence nodes give, or a latent's `u64`.
fn sequence_handle(value: &PropertyValue) -> u32 {
    match value {
        PropertyValue::U64(v) => u32::try_from(*v).unwrap_or(0),
        other => unsigned(other),
    }
}

/// A pause node: holds (`paused`) or lets go of a sequence.
fn pause_node(name: &'static str, paused: bool) -> Native {
    let call: crate::natives_context::ContextFn = if paused {
        |host, _, args| {
            let handle = sequence_handle(&args[0]);
            let done = self::host(host, false, |state, world| {
                crate::api_cinematics::sequence_pause(state, world, handle, true)
            });
            Ok(Some(PropertyValue::Bool(done)))
        }
    } else {
        |host, _, args| {
            let handle = sequence_handle(&args[0]);
            let done = self::host(host, false, |state, world| {
                crate::api_cinematics::sequence_pause(state, world, handle, false)
            });
            Ok(Some(PropertyValue::Bool(done)))
        }
    };
    context(
        name,
        IMPURE,
        &[("handle", TypeDesc::U32)],
        Some(TypeDesc::Bool),
        call,
    )
    .at("Sequences", &["sequence_pause"])
}

fn cinematics() -> Vec<Native> {
    // `play_shot` waits for the shot to end: its start is the shot's handle (0 when it did not
    // start, which fails the node), its poll done once the sequence has stopped.
    let [play_shot, play_shot_poll] = crate::natives::latent(
        "play_shot",
        &[("path", TypeDesc::Asset), ("shot", TypeDesc::String)],
        &[],
        |host, _, args| {
            let (path, shot) = (text(&args[0]), text(&args[1]));
            let handle = self::host(host, 0, |state, world| {
                crate::api_cinematics::sequence_play_shot(state, world, path, shot)
            });
            Ok(Some(PropertyValue::U64(u64::from(handle))))
        },
        |host, _, args| {
            let handle = sequence_handle(&args[0]);
            let (done, ok) = match handle {
                0 => (true, false),
                _ => {
                    let time = self::host(host, -1.0, |state, world| {
                        crate::api_action::sequence_time(state, world, handle)
                    });
                    (time < 0.0, true)
                }
            };
            Ok(Some(results(vec![
                ("done", PropertyValue::Bool(done)),
                ("ok", PropertyValue::Bool(ok)),
            ])))
        },
    );
    vec![
        pause_node("pause_sequence", true),
        pause_node("resume_sequence", false),
        context(
            "seek_sequence",
            IMPURE,
            &[("handle", TypeDesc::U32), ("seconds", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (handle, seconds) = (sequence_handle(&args[0]), float(&args[1]));
                let done = self::host(host, false, |state, world| {
                    crate::api_cinematics::sequence_seek(state, world, handle, seconds)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Sequences", &["sequence_seek"]),
        context(
            "bind_sequence",
            IMPURE,
            &[
                ("handle", TypeDesc::U32),
                ("path", TypeDesc::String),
                entity(),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (handle, path) = (sequence_handle(&args[0]), text(&args[1]));
                let who = target(me, &args[2]);
                let done = self::host(host, false, |state, world| {
                    crate::api_cinematics::sequence_bind(state, world, handle, path, who)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Sequences", &["sequence_bind"]),
        play_shot.at("Sequences", &["sequence_play_shot", "sequence_time"]),
        play_shot_poll,
        // Starts one shot without waiting for it: its handle, 0 if it did not start.
        context(
            "start_shot",
            IMPURE,
            &[("path", TypeDesc::Asset), ("shot", TypeDesc::String)],
            Some(TypeDesc::U32),
            |host, _, args| {
                let (path, shot) = (text(&args[0]), text(&args[1]));
                let handle = self::host(host, 0, |state, world| {
                    crate::api_cinematics::sequence_play_shot(state, world, path, shot)
                });
                Ok(Some(PropertyValue::U32(handle)))
            },
        )
        .at("Sequences", &["sequence_play_shot"]),
        context(
            "screen_fade",
            PURE,
            &[],
            Some(TypeDesc::F32),
            |host, _, _| {
                let fade = parallel(host, 0.0, |state, world| {
                    crate::api_cinematics::sequence_fade(state, world)
                });
                Ok(Some(PropertyValue::F32(fade)))
            },
        )
        .at("Sequences", &["sequence_fade"]),
        context(
            "set_cinematic_camera",
            IMPURE,
            &[
                entity(),
                ("control", TypeDesc::U32),
                ("value", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (control, value) = (unsigned(&args[1]), float(&args[2]));
                let done = own(host, who, false, |state, world| {
                    crate::api_cinematics::cine_camera_set(state, world, who, control, value)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Camera|Cinematic", &["cine_camera_set"]),
        context(
            "cinematic_camera",
            PURE,
            &[entity(), ("control", TypeDesc::U32)],
            Some(crate::natives::outputs_struct(
                "cinematic_camera",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F32)],
            )),
            |host, me, args| {
                let who = target(me, &args[0]);
                let control = unsigned(&args[1]);
                let value = parallel(host, f32::NAN, |state, world| {
                    crate::api_cinematics::cine_camera_get(state, world, who, control)
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(!value.is_nan())),
                    (
                        "value",
                        PropertyValue::F32(if value.is_nan() { 0.0 } else { value }),
                    ),
                ])))
            },
        )
        .at("Camera|Cinematic", &["cine_camera_get"]),
        context(
            "cinematic_look_at",
            IMPURE,
            &[
                entity(),
                ("target", TypeDesc::String),
                ("lag", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (path, lag) = (text(&args[1]), float(&args[2]));
                let done = own(host, who, false, |state, world| {
                    crate::api_cinematics::cine_camera_look_at(state, world, who, path, lag)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Camera|Cinematic", &["cine_camera_look_at"]),
        context(
            "cinematic_focus_on",
            IMPURE,
            &[
                entity(),
                ("target", TypeDesc::String),
                ("offset", TypeDesc::F32),
                ("lag", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (path, offset, lag) = (text(&args[1]), float(&args[2]), float(&args[3]));
                let done = own(host, who, false, |state, world| {
                    crate::api_cinematics::cine_camera_focus_on(
                        state, world, who, path, offset, lag,
                    )
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Camera|Cinematic", &["cine_camera_focus_on"]),
        context(
            "record_take",
            IMPURE,
            &[("targets", TypeDesc::Array(Box::new(TypeDesc::String)))],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let targets = strings(&args[0]);
                let done = self::host(host, false, |state, world| {
                    crate::api_cinematics::start_take(state, world, targets)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Sequences|Takes", &["take_record_start"]),
        context(
            "stop_take",
            IMPURE,
            &[("path", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let path = text(&args[0]);
                let done = self::host(host, false, |state, world| {
                    crate::api_cinematics::take_record_stop(state, world, path)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Sequences|Takes", &["take_record_stop"]),
    ]
}

// ----- UI designer (Phase 82) -------------------------------------------------------------------

/// A layout node setting one kind of value (`value` is the pin of that kind).
fn set_layout_value(name: &'static str, value: TypeDesc, call: &'static [&'static str]) -> Native {
    let f: crate::natives_context::ContextFn = match value {
        TypeDesc::F64 => |host, _, args| {
            let (ui, name, value) = (unsigned(&args[0]), text(&args[1]), number(&args[2]));
            let done = self::host(host, false, |state, world| {
                crate::api_ui_designer::ui_layout_set_number(state, world, ui, name, value)
            });
            Ok(Some(PropertyValue::Bool(done)))
        },
        TypeDesc::String => |host, _, args| {
            let (ui, name, value) = (unsigned(&args[0]), text(&args[1]), text(&args[2]));
            let done = self::host(host, false, |state, world| {
                crate::api_ui_designer::ui_layout_set_text(state, world, ui, name, value)
            });
            Ok(Some(PropertyValue::Bool(done)))
        },
        _ => |host, _, args| {
            let (ui, name, value) = (unsigned(&args[0]), text(&args[1]), boolean(&args[2]));
            let done = self::host(host, false, |state, world| {
                crate::api_ui_designer::ui_layout_set_bool(state, world, ui, name, value)
            });
            Ok(Some(PropertyValue::Bool(done)))
        },
    };
    context(
        name,
        IMPURE,
        &[
            ("layout", TypeDesc::U32),
            ("name", TypeDesc::String),
            ("value", value),
        ],
        Some(TypeDesc::Bool),
        f,
    )
    .at("UI|Layouts", call)
}

/// A node taking a layout and one text (a name, a state, an id) and answering a bool.
fn layout_text_node(
    name: &'static str,
    flags: ackee_reflect::FunctionFlags,
    pin: &'static str,
    call: crate::natives_context::ContextFn,
    covers: &'static [&'static str],
) -> Native {
    context(
        name,
        flags,
        &[("layout", TypeDesc::U32), (pin, TypeDesc::String)],
        Some(TypeDesc::Bool),
        call,
    )
    .at("UI|Layouts", covers)
}

fn ui_designer() -> Vec<Native> {
    vec![
        context(
            "open_layout",
            IMPURE,
            &[("path", TypeDesc::String)],
            Some(TypeDesc::U32),
            |host, _, args| {
                let path = text(&args[0]);
                let handle = self::host(host, 0, |state, world| {
                    crate::api_ui_designer::ui_layout_open(state, world, path)
                });
                Ok(Some(PropertyValue::U32(handle)))
            },
        )
        .at("UI|Layouts", &["ui_layout_open"]),
        context(
            "close_layout",
            IMPURE,
            &[("layout", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let ui = unsigned(&args[0]);
                let done = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_layout_close(state, world, ui)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("UI|Layouts", &["ui_layout_close"]),
        set_layout_value(
            "set_layout_number",
            TypeDesc::F64,
            &["ui_layout_set_number"],
        ),
        set_layout_value("set_layout_text", TypeDesc::String, &["ui_layout_set_text"]),
        set_layout_value("set_layout_bool", TypeDesc::Bool, &["ui_layout_set_bool"]),
        context(
            "layout_number",
            PURE,
            &[("layout", TypeDesc::U32), ("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "layout_number",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F64)],
            )),
            |host, _, args| {
                let (ui, name) = (unsigned(&args[0]), text(&args[1]));
                let value = self::host(host, f64::NAN, |state, world| {
                    crate::api_ui_designer::ui_layout_get_number(state, world, ui, name)
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(!value.is_nan())),
                    (
                        "value",
                        PropertyValue::F64(if value.is_nan() { 0.0 } else { value }),
                    ),
                ])))
            },
        )
        .at("UI|Layouts", &["ui_layout_get_number"]),
        context(
            "layout_text",
            PURE,
            &[("layout", TypeDesc::U32), ("name", TypeDesc::String)],
            Some(TypeDesc::String),
            |host, _, args| {
                let (ui, name) = (unsigned(&args[0]), text(&args[1]));
                let value = read_text(|out| {
                    self::host(host, 0, |state, world| {
                        crate::api_ui_designer::ui_layout_get_text(state, world, ui, name, out)
                    })
                });
                Ok(Some(PropertyValue::String(value)))
            },
        )
        .at("UI|Layouts", &["ui_layout_get_text"]),
        layout_text_node(
            "set_layout_theme",
            IMPURE,
            "theme",
            |host, _, args| {
                let (ui, theme) = (unsigned(&args[0]), text(&args[1]));
                let done = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_layout_set_theme(state, world, ui, theme)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
            &["ui_layout_set_theme"],
        ),
        layout_text_node(
            "play_layout_animation",
            IMPURE,
            "animation",
            |host, _, args| {
                let (ui, animation) = (unsigned(&args[0]), text(&args[1]));
                let done = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_layout_play(state, world, ui, animation)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
            &["ui_layout_play"],
        ),
        layout_text_node(
            "go_to_layout_state",
            IMPURE,
            "state",
            |host, _, args| {
                let (ui, to) = (unsigned(&args[0]), text(&args[1]));
                let done = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_layout_go_to(state, world, ui, to)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
            &["ui_layout_go_to"],
        ),
        // Draws the layout; its result is whether the player asked to go back (a Branch on it
        // is the needs' exec out "Back": a native node has one exec out).
        context(
            "draw_layout",
            IMPURE,
            &[("layout", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let ui = unsigned(&args[0]);
                let back = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_layout_draw(state, world, ui)
                });
                Ok(Some(PropertyValue::Bool(back)))
            },
        )
        .at("UI|Layouts", &["ui_layout_draw"]),
        // What a layout's last draw fired: the graph's "On Layout Event", read straight after
        // the draw (the ids are the draw's, cleared by the next one).
        layout_text_node(
            "layout_fired",
            PURE,
            "id",
            |host, _, args| {
                let (ui, id) = (unsigned(&args[0]), text(&args[1]));
                let fired = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_layout_fired(state, world, ui, id)
                });
                Ok(Some(PropertyValue::Bool(fired)))
            },
            &["ui_layout_fired"],
        ),
        layout_text_node(
            "push_screen",
            IMPURE,
            "name",
            |host, _, args| {
                let (ui, name) = (unsigned(&args[0]), text(&args[1]));
                let done = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_screen_push(state, world, ui, name)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
            &["ui_screen_push"],
        ),
        context(
            "pop_screen",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let done = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_screen_pop(state, world)
                });
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("UI|Layouts", &["ui_screen_pop"]),
        context(
            "top_screen",
            PURE,
            &[],
            Some(TypeDesc::String),
            |host, _, _| {
                let name = read_text(|out| {
                    self::host(host, 0, |state, world| {
                        crate::api_ui_designer::ui_screen_top(state, world, out)
                    })
                });
                Ok(Some(PropertyValue::String(name)))
            },
        )
        .at("UI|Layouts", &["ui_screen_top"]),
        context(
            "draw_screens",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let back = self::host(host, false, |state, world| {
                    crate::api_ui_designer::ui_screens_draw(state, world)
                });
                Ok(Some(PropertyValue::Bool(back)))
            },
        )
        .at("UI|Layouts", &["ui_screens_draw"]),
    ]
}

// ----- Low latency (ADR 0126) -------------------------------------------------------------------

fn low_latency() -> Vec<Native> {
    vec![
        context(
            "low_latency_technology",
            PURE,
            &[],
            Some(TypeDesc::U32),
            |host, _, _| {
                let technology = self::host(
                    host,
                    ACKEE_LATENCY_TECH_NONE,
                    crate::api_latency::low_latency_technology,
                );
                Ok(Some(PropertyValue::U32(technology)))
            },
        )
        .at("Settings|Low Latency", &["low_latency_technology"]),
        context(
            "low_latency_reason",
            PURE,
            &[],
            Some(TypeDesc::String),
            |host, _, _| {
                let reason = read_text(|out| {
                    self::host(host, 0, |state, world| {
                        crate::api_latency::low_latency_reason(state, world, out)
                    })
                });
                Ok(Some(PropertyValue::String(reason)))
            },
        )
        .at("Settings|Low Latency", &["low_latency_reason"]),
        context(
            "set_low_latency",
            IMPURE,
            &[("mode", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let mode = unsigned(&args[0]);
                let set = self::host(host, false, |state, world| {
                    crate::api_latency::low_latency_set(state, world, mode)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Settings|Low Latency", &["low_latency_set"]),
        context(
            "low_latency",
            PURE,
            &[],
            Some(TypeDesc::U32),
            |host, _, _| {
                let mode = self::host(
                    host,
                    ACKEE_LOW_LATENCY_OFF,
                    crate::api_latency::low_latency_get,
                );
                Ok(Some(PropertyValue::U32(mode)))
            },
        )
        .at("Settings|Low Latency", &["low_latency_get"]),
        context(
            "latency_report",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "latency_report",
                &[
                    ("found", TypeDesc::Bool),
                    ("frame", TypeDesc::U64),
                    ("driver_frames", TypeDesc::U32),
                    ("input_to_present_ms", TypeDesc::F32),
                    ("driver_total_ms", TypeDesc::F32),
                    ("driver_game_ms", TypeDesc::F32),
                    ("driver_render_ms", TypeDesc::F32),
                    ("simulation_ms", TypeDesc::F32),
                    ("render_submit_ms", TypeDesc::F32),
                    ("present_ms", TypeDesc::F32),
                    ("driver_ms", TypeDesc::F32),
                    ("os_render_queue_ms", TypeDesc::F32),
                    ("gpu_render_ms", TypeDesc::F32),
                ],
            )),
            |host, _, _| {
                let mut out = AckeeLatencyReport::default();
                let found = self::host(host, false, |state, world| {
                    crate::api_latency::latency_report(
                        state,
                        world,
                        ackee_abi_core::SizedOut::to(&mut out),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("frame", PropertyValue::U64(out.frame)),
                    ("driver_frames", PropertyValue::U32(out.driver_frames)),
                    (
                        "input_to_present_ms",
                        PropertyValue::F32(out.input_to_present_ms),
                    ),
                    ("driver_total_ms", PropertyValue::F32(out.driver_total_ms)),
                    ("driver_game_ms", PropertyValue::F32(out.driver_game_ms)),
                    ("driver_render_ms", PropertyValue::F32(out.driver_render_ms)),
                    ("simulation_ms", PropertyValue::F32(out.simulation_ms)),
                    ("render_submit_ms", PropertyValue::F32(out.render_submit_ms)),
                    ("present_ms", PropertyValue::F32(out.present_ms)),
                    ("driver_ms", PropertyValue::F32(out.driver_ms)),
                    (
                        "os_render_queue_ms",
                        PropertyValue::F32(out.os_render_queue_ms),
                    ),
                    ("gpu_render_ms", PropertyValue::F32(out.gpu_render_ms)),
                ])))
            },
        )
        .at("Settings|Low Latency", &["latency_report"]),
    ]
}
