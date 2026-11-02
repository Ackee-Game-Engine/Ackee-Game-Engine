//! ABI 1.51's calls as graph nodes (ADR 0125), by area.
//!
//! Unlike the older nodes, which call through [`HOST_API`](crate::api::HOST_API)'s `extern "C"`
//! entries in `unsafe` blocks, these call the safe engine function behind each row of
//! `abi_table.rs` directly, through the row's own mode ([`host`], [`parallel`], [`own`]); an
//! out-parameter is the host's own memory ([`ackee_abi_core::Out::to`] and the like). A graph
//! therefore gets exactly what a module's call gets, the decoding of the module's pointers
//! aside, and the nodes add no `unsafe`.

#![allow(dead_code, unused_imports)]

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_script_api::*;

use crate::api::HostState;
use crate::natives::{Native, results};
use crate::natives_api::{
    Answer, IMPURE, PURE, boolean, color, entity, int, number, out_quat, out_v2, out_v3, quat,
    rect, unsigned, v2, v3, wide,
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
fn read_text(mut read: impl FnMut(ackee_abi_core::TextOut<'_>) -> usize) -> String {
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
