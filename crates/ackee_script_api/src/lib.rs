//! The stable C ABI between the engine and gameplay modules written in C++ or Rust.
//!
//! Everything here is plain data (`#[repr(C)]`) or `extern "C"` function
//! pointers. The C header `sdk/cpp/include/ackee/ackee_api.h` is generated from
//! this file with cbindgen; `cargo test -p ackee_script_api` fails if it is out
//! of date, and `ACKEE_BLESS=1 cargo test -p ackee_script_api` regenerates it.
//!
//! # Module protocol
//! A module is a shared library exporting one function:
//!
//! ```c
//! const AckeeModuleDesc* ackee_module_init(const AckeeApi* api);
//! ```
//!
//! The host calls it once after loading. The returned description (and every
//! pointer inside it) must stay valid until the module is unloaded. The host
//! allocates each component object (`size`/`align` bytes) and calls
//! `construct` to initialize it in place and `destruct` before freeing it.
//! Callbacks return [`ACKEE_OK`] or [`ACKEE_ERROR`] and must never unwind
//! (no C++ exceptions or Rust panics may cross the boundary).
//!
//! # Versioning
//! A module is compatible when its `abi_major` equals the host's and its
//! `abi_minor` is not newer. New functions are only ever appended to
//! [`AckeeApi`], which bumps the minor version.
//!
//! The structs a module hands to the host ([`AckeeModuleDesc`], [`AckeeComponentInfo`],
//! [`AckeeFieldInfo`]) are frozen as they were in 1.2: modules own those arrays, so
//! their layout can't grow. Since 1.3, `AckeeModuleDesc` ends with an `ext` pointer
//! (read only when the module's `abi_minor` is at least 3) to an [`AckeeModuleExt`]
//! whose tables record their own sizes; new module data is appended there. Since 1.4 the
//! extension tables also describe property metadata, enums, structs, functions and events,
//! and since 1.5 the API has the full physics set: forces, torques, impulses at a point,
//! angular velocity, layer masks, shape casts and joints. 1.6 adds ragdoll control, and 1.7
//! networking: roles, authority and ownership, networked spawns, RPC calls, and the
//! `on_rep_notify`, `on_client_connected` and `on_client_disconnected` callbacks. 1.8 adds
//! terrain queries: the height, normal and dominant layer of the ground under a point.
//! 1.9 adds the component extension table's `flags`, whose first flag lets a type's callbacks
//! run on several threads, and 1.10 the physical camera's focus distance and exposure
//! compensation and the global material parameters. 1.11 adds named graphics settings and the
//! window's resolution, 1.12 raw mouse motion, mouse capture, looking inside a save slot and
//! quitting, and 1.13 player settings and reloading the startup scene. 1.14 adds characters:
//! animation-graph parameters and states, the clip events a graph fired, rigs (inverse kinematics,
//! look-at and foot placement), socket transforms, blendshape weights, facial performances,
//! character variants, and the wind their hair and clothes feel. 1.15 adds the weather and the
//! clock: reading and setting the whole state, presets by name, the time of day, where the sun
//! is, the weather events of the tick, and looping sounds with their volume and their stop.
//! 1.16 adds loading another scene file in the running one's place: a game with more than
//! one level. 1.17 adds gamepads: buttons, analog axes and sticks with their deadzones,
//! rumble, which device the player last touched and which family of pad it is, the names
//! of an input map's bindings for button prompts, and the mouse wheel.
//! 1.18 adds navigation (Phase 27): paths for a scene's agent types with the off-mesh links
//! they take, nearest and random points, a raycast along the floor, floor heights, area
//! costs, links switched on and off, rebuilds of a region, and whether a path went stale.
//! 1.19 adds reverb on a mixer bus: setting a bus's reverb (mix, feedback, damping and
//! pre-delay, eased over a time) over whatever the scene's reverb zones give it, and handing
//! the bus back to the zones. 1.20 adds the window's mode and the monitors: windowed, a
//! borderless window, borderless or exclusive fullscreen on a chosen monitor, the monitors a
//! window can be on, and the display modes exclusive fullscreen can switch each one to. 1.21
//! adds consent: what the player agreed to share (crash reports and telemetry, each), read and
//! set, and how many crash reports earlier runs left. 1.22 adds what a shipped game needs from
//! the engine for its players (Phase 31): sounds at a point or on a moving entity, heard from
//! the active camera; fonts of the game's own with fallbacks, wrapped and measured text and a
//! clip rectangle; the text the player typed, the IME while a text field has focus and the
//! names a keyboard layout prints on its keys; and debug lines from gameplay. 1.23 adds holding
//! still and loading ahead (Phase 32): the game's clock paused or scaled, the real frame time
//! for menus, and assets preloaded on the I/O workers with how far each has got. 1.24 adds feet
//! that stay put (Phase 35): foot locking, toe roll and stride warping switched per foot at run
//! time, and what each foot is doing (pinned and where, how far it rolled, its stride ratio).
//! 1.25 adds listening across entities (Phase 37f): one component's function bound to another
//! entity's event, called in the order bindings were made, and script components found, added
//! and removed by type.

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_void};

/// Major ABI version. Bumped only for breaking changes.
pub const ACKEE_API_VERSION_MAJOR: u32 = 1;
/// Minor ABI version. Bumped when functions are appended to [`AckeeApi`].
pub const ACKEE_API_VERSION_MINOR: u32 = 67;
/// The first minor version with [`AckeeApi::scene_load`].
pub const ACKEE_SCENE_LOAD_MINOR: u32 = 16;
/// The first minor version with the gamepad calls ([`AckeeApi::pad_count`] to
/// [`AckeeApi::input_binding_name`]) and [`AckeeApi::mouse_wheel`].
pub const ACKEE_GAMEPAD_MINOR: u32 = 17;
/// The first minor version with the navigation calls ([`AckeeApi::nav_agent`] to
/// [`AckeeApi::nav_path_stale`]). Modules check [`AckeeApi::abi_minor`] against it; the SDKs
/// do it for you.
pub const ACKEE_NAVIGATION_MINOR: u32 = 18;
/// The first minor version with the bus reverb calls ([`AckeeApi::sound_set_reverb`] and
/// [`AckeeApi::sound_clear_reverb`]). Modules check [`AckeeApi::abi_minor`] against it; the
/// SDKs do it for you.
pub const ACKEE_REVERB_MINOR: u32 = 19;
/// The first minor version with the window mode and monitor calls
/// ([`AckeeApi::window_mode_get`] to [`AckeeApi::display_mode_get`]). Modules check
/// [`AckeeApi::abi_minor`] against it; the SDKs do it for you.
pub const ACKEE_DISPLAY_MINOR: u32 = 20;
/// The first minor version with the consent calls ([`AckeeApi::consent_get`],
/// [`AckeeApi::consent_set`] and [`AckeeApi::crash_reports_pending`]). Modules check
/// [`AckeeApi::abi_minor`] against it; the SDKs do it for you.
pub const ACKEE_CONSENT_MINOR: u32 = 21;
/// The first minor version with positional sounds ([`AckeeApi::sound_play_at`] and
/// [`AckeeApi::sound_attach`]). Modules check [`AckeeApi::abi_minor`] against it; the SDKs do
/// it for you.
pub const ACKEE_SPATIAL_SOUND_MINOR: u32 = 22;
/// The first minor version with fonts, wrapped and measured text and the clip rectangle
/// ([`AckeeApi::ui_font`] to [`AckeeApi::ui_set_clip`]).
pub const ACKEE_FONTS_MINOR: u32 = 22;
/// The first minor version with typed text and key labels ([`AckeeApi::input_text`],
/// [`AckeeApi::input_text_capture`] and [`AckeeApi::input_key_label`]).
pub const ACKEE_TEXT_INPUT_MINOR: u32 = 22;
/// The first minor version with [`AckeeApi::debug_line`].
pub const ACKEE_DEBUG_LINE_MINOR: u32 = 22;
/// The first minor version with the pause and the time scale ([`AckeeApi::time_set_paused`] to
/// [`AckeeApi::time_scale`]). Modules check [`AckeeApi::abi_minor`] against it; the SDKs do it
/// for you.
pub const ACKEE_TIME_CONTROL_MINOR: u32 = 23;
/// The first minor version with [`AckeeApi::asset_preload`] and [`AckeeApi::asset_state`].
pub const ACKEE_PRELOAD_MINOR: u32 = 23;
/// The first minor version with [`AckeeApi::foot_features_set`] and [`AckeeApi::foot_state`].
pub const ACKEE_FOOT_FEATURES_MINOR: u32 = 24;
/// The first minor version with [`AckeeApi::event_bind`] to
/// [`AckeeApi::entities_with_component`].
pub const ACKEE_EVENT_BIND_MINOR: u32 = 25;
/// The first minor version with [`AckeeApi::audio_bus_volume_set`] to
/// [`AckeeApi::character_resize`] (Phase 39).
pub const ACKEE_SHIPSHAPE_MINOR: u32 = 26;
/// The first minor version with [`AckeeApi::audio_bus_find`] to [`AckeeApi::music_stop`]
/// (Phase 40).
pub const ACKEE_HEARD_MINOR: u32 = 27;
/// The first minor version with [`AckeeApi::sequence_play`] to
/// [`AckeeApi::property_clip_stop`] (Phase 42).
pub const ACKEE_ACTION_MINOR: u32 = 28;
/// The first minor version with [`AckeeApi::scene_add`] to
/// [`AckeeApi::scene_change_progress`] (Phase 43).
pub const ACKEE_STREAMING_MINOR: u32 = 29;
/// The first minor version with [`AckeeApi::achievement_unlock`] to [`AckeeApi::test_pass`],
/// and with [`AckeeModuleExt::tests`] (Phase 44).
pub const ACKEE_STOREFRONT_MINOR: u32 = 30;
/// The first minor version with [`AckeeApi::blackboard_get_bool`] to [`AckeeApi::env_query`]:
/// blackboards, behaviour trees, perception and environment queries (Phase 45).
pub const ACKEE_AGENTS_MINOR: u32 = 31;
/// The first minor version with [`AckeeApi::vehicle_set_input`], [`AckeeApi::vehicle_state`]
/// and [`AckeeApi::vehicle_wheel`] (Phase 46).
pub const ACKEE_VEHICLE_MINOR: u32 = 32;
/// The first minor version with [`AckeeApi::sky_set`], [`AckeeApi::sky_blend`],
/// [`AckeeApi::sky_rotation`] and [`AckeeApi::sky_exposure`] (Phase 50).
pub const ACKEE_SKY_MINOR: u32 = 33;
/// The first minor version with [`AckeeApi::terrain_biome_at`] and
/// [`AckeeApi::terrain_scatter_near`] (Phase 51).
pub const ACKEE_TERRAIN_GEN_MINOR: u32 = 34;
/// The first minor version with [`AckeeApi::water_height_at`] to [`AckeeApi::in_water`]
/// (Phase 52).
pub const ACKEE_WATER_MINOR: u32 = 35;
/// The first minor version with [`AckeeApi::weather_at`] to [`AckeeApi::season_get`]: the
/// weather over the world, storms, forecasts and seasons (Phase 53).
pub const ACKEE_WEATHER_MAP_MINOR: u32 = 36;
/// The first minor version with [`AckeeApi::tag_add`] to [`AckeeApi::input_rebind_reset`]:
/// gameplay tags, attributes and effects, data tables, smart objects and input contexts
/// (Phase 54).
pub const ACKEE_GAMEPLAY_MINOR: u32 = 37;
/// The first minor version with [`AckeeApi::world_origin_get`] and
/// [`AckeeApi::world_origin_rebase`]: a floating origin (Phase 55).
pub const ACKEE_WORLD_ORIGIN_MINOR: u32 = 38;
/// The first minor version with the 2D calls, [`AckeeApi::body2d_velocity`] to
/// [`AckeeApi::light2d_set`] (Phase 58).
pub const ACKEE_TWO_D_MINOR: u32 = 39;
/// The first minor version with the UI and accessibility calls, [`AckeeApi::ui_rounded_rect`]
/// to [`AckeeApi::ui_world_hit`] (Phase 59).
pub const ACKEE_UI_MINOR: u32 = 40;
/// The first minor version with local players and the pads' extras, [`AckeeApi::players_set_joining`]
/// to [`AckeeApi::steam_deck`] (Phase 60).
pub const ACKEE_LOCAL_PLAYERS_MINOR: u32 = 41;
/// The first minor version with voice chat and the connection's events,
/// [`AckeeApi::voice_set_mode`] to [`AckeeApi::net_reconnecting`] (Phase 61).
pub const ACKEE_STAYING_CONNECTED_MINOR: u32 = 42;
/// The first minor version with destruction and soft bodies, [`AckeeApi::destruction_damage_at`]
/// to [`AckeeApi::soft_body_set_compliance`] (Phase 62).
pub const ACKEE_DESTRUCTION_MINOR: u32 = 43;
/// The first minor version with crowds and post effects, [`AckeeApi::vat_member_count`] to
/// [`AckeeApi::post_effect_enable`] (Phase 63).
pub const ACKEE_RENDER_EXTRAS_MINOR: u32 = 44;
/// The first minor version with synths, [`AckeeApi::synth_play`] to
/// [`AckeeApi::synth_playing`] (Phase 64).
pub const ACKEE_SYNTH_MINOR: u32 = 45;
/// The first minor version with full-body IK, [`AckeeApi::fbik_set_effector`] to
/// [`AckeeApi::fbik_effector_error`] (Phase 65).
pub const ACKEE_FULL_BODY_MINOR: u32 = 46;
/// The first minor version with required components and observers,
/// [`AckeeApi::component_require`] to [`AckeeApi::event_trigger`] (Phase 66).
pub const ACKEE_REACTIVITY_MINOR: u32 = 47;
/// [`AckeeApi::observer_add`]: the observer is called when the component `subject` is added to
/// an entity that did not have it.
pub const ACKEE_OBSERVE_ADDED: u32 = 0;
/// When the component `subject` changes (or is replaced) on an entity that already had it.
pub const ACKEE_OBSERVE_CHANGED: u32 = 1;
/// When the component `subject` is about to be removed, or its entity despawned.
pub const ACKEE_OBSERVE_REMOVED: u32 = 2;
/// When the event `subject` is triggered on an entity ([`AckeeApi::event_trigger`]).
pub const ACKEE_OBSERVE_EVENT: u32 = 3;
/// The first minor version with the agents of walking crowds, [`AckeeApi::crowd_agent_count`]
/// to [`AckeeApi::crowd_agent`] (Phase 67).
pub const ACKEE_CROWD_AGENTS_MINOR: u32 = 48;
/// The first minor version with host migration switched from gameplay,
/// [`AckeeApi::net_set_host_migration`] and [`AckeeApi::net_host_migration`] (Phase 61).
pub const ACKEE_HOST_MIGRATION_MINOR: u32 = 49;
/// The first minor version with [`AckeeApi::platform_services_reason`] (Phase 44).
pub const ACKEE_SERVICES_REASON_MINOR: u32 = 49;
/// The first minor version with [`AckeeApi::save_delete`] (Phase 44).
pub const ACKEE_SAVE_DELETE_MINOR: u32 = 49;
/// The first minor version with [`AckeeApi::sky_image_weight`] and
/// [`AckeeApi::sky_night_set`] (Phase 50).
pub const ACKEE_SKY_NIGHT_MINOR: u32 = 49;
/// The first minor version with the equalisers, [`AckeeApi::audio_bus_eq_set`] and
/// [`AckeeApi::sound_eq_set`] (Phase 40a).
pub const ACKEE_EQ_MINOR: u32 = 49;
/// An equaliser's first band: a low shelf.
pub const ACKEE_EQ_LOW_SHELF: u32 = 0;
/// Its second: a peak.
pub const ACKEE_EQ_PEAK: u32 = 1;
/// Its third: a high shelf.
pub const ACKEE_EQ_HIGH_SHELF: u32 = 2;
/// The first minor version with the lens drops switched from gameplay,
/// [`AckeeApi::weather_lens_drops_set`] and [`AckeeApi::weather_lens_drops_get`] (Phase 53).
pub const ACKEE_LENS_DROPS_MINOR: u32 = 49;
/// The first minor version with an action's bindings read and set,
/// [`AckeeApi::input_bindings_get`] and [`AckeeApi::input_bindings_set`] (Phase 54).
pub const ACKEE_BINDINGS_MINOR: u32 = 49;
/// [`AckeeBinding::kind`]: a key of the keyboard.
pub const ACKEE_BINDING_KEY: u32 = 0;
/// A mouse button.
pub const ACKEE_BINDING_MOUSE: u32 = 1;
/// The mouse wheel turned one way.
pub const ACKEE_BINDING_WHEEL: u32 = 2;
/// A button of the player's pad.
pub const ACKEE_BINDING_PAD_BUTTON: u32 = 3;
/// An axis of the player's pad pushed one way past a threshold.
pub const ACKEE_BINDING_PAD_AXIS: u32 = 4;
/// [`AckeeBinding::code`] of a wheel binding: the wheel turned away from the player.
pub const ACKEE_WHEEL_UP: u32 = 0;
pub const ACKEE_WHEEL_DOWN: u32 = 1;
/// A tilting wheel's or a touchpad's sideways scroll.
pub const ACKEE_WHEEL_LEFT: u32 = 2;
pub const ACKEE_WHEEL_RIGHT: u32 = 3;
/// [`AckeeBinding::direction`] of a pad axis binding: pushed towards +1.
pub const ACKEE_AXIS_POSITIVE: u32 = 0;
/// Pushed towards -1.
pub const ACKEE_AXIS_NEGATIVE: u32 = 1;
/// The first minor version with [`AckeeApi::ui_accessible`] and
/// [`AckeeApi::ui_world_canvas_depth_test`] (Phase 59).
pub const ACKEE_ACCESSIBLE_MINOR: u32 = 49;
/// [`AckeeApi::ui_accessible`]'s roles: text that is read and not used.
pub const ACKEE_ROLE_LABEL: u32 = 0;
/// A button.
pub const ACKEE_ROLE_BUTTON: u32 = 1;
/// A switch, on or off (a check box).
pub const ACKEE_ROLE_TOGGLE: u32 = 2;
/// A slider.
pub const ACKEE_ROLE_SLIDER: u32 = 3;
/// An item of a list.
pub const ACKEE_ROLE_LIST_ITEM: u32 = 4;
/// A tab.
pub const ACKEE_ROLE_TAB: u32 = 5;
/// A field the player types into.
pub const ACKEE_ROLE_TEXT_FIELD: u32 = 6;
/// A choice stepped through one option at a time (a combo box).
pub const ACKEE_ROLE_CYCLE: u32 = 7;
/// The first minor version with a crowd's distance bands set and read,
/// [`AckeeApi::crowd_bands_set`] and [`AckeeApi::crowd_bands_get`] (Phase 67c).
pub const ACKEE_CROWD_BANDS_MINOR: u32 = 49;
/// The first minor version with impostors set and cleared from gameplay,
/// [`AckeeApi::impostor_set`] and [`AckeeApi::impostor_clear`] (Phase 51g).
pub const ACKEE_IMPOSTOR_MINOR: u32 = 49;
/// The first minor version with an entity's particles counted and hashed,
/// [`AckeeApi::particle_count`] and [`AckeeApi::particle_state_hash`] (Phase 41).
pub const ACKEE_PARTICLE_STATE_MINOR: u32 = 49;
/// The first minor version whose component extension table says what a component requires
/// ([`AckeeComponentExt::requirements`], Phase 66a).
pub const ACKEE_REQUIREMENTS_MINOR: u32 = 49;
/// The first minor version with DLC, [`AckeeApi::dlc_owned`], [`AckeeApi::store_open`] and
/// [`AckeeApi::dlc_take_installed`] (Phase 44f).
pub const ACKEE_DLC_MINOR: u32 = 50;
/// The first minor version with a 2D skeleton's events and a 2D light's shape,
/// [`AckeeApi::skeleton2d_event_count`], [`AckeeApi::skeleton2d_event`] and
/// [`AckeeApi::light2d_set_shape`] (Phases 58d and 58c).
pub const ACKEE_TWO_D_EXTRAS_MINOR: u32 = 51;
/// The first minor version with deep snow and mud at a point and the weather an entity
/// feels, [`AckeeApi::weather_deep_snow_resistance`], [`AckeeApi::weather_deep_snow_depth`],
/// [`AckeeApi::weather_mud`] and [`AckeeApi::weather_for`] (Phases 53f and 54a).
pub const ACKEE_WEATHER_SURFACES_MINOR: u32 = 51;
/// The first minor version with data layers and the streaming grid from gameplay,
/// [`AckeeApi::data_layer_set`], [`AckeeApi::data_layer_get`], [`AckeeApi::grid_cell_state`],
/// [`AckeeApi::grid_ready_at`] and [`AckeeApi::grid_hold_clock`] (Phase 77).
pub const ACKEE_FAR_FIELD_MINOR: u32 = 51;
/// The first minor version with material parameters set on one entity,
/// [`AckeeApi::material_entity_parameter_set`], [`AckeeApi::material_entity_parameter_get`]
/// and [`AckeeApi::material_entity_parameters_clear`] (Phase 74c).
pub const ACKEE_ENTITY_MATERIALS_MINOR: u32 = 51;
/// The first minor version with effects' data channels from gameplay,
/// [`AckeeApi::fx_channel_write`] and [`AckeeApi::fx_channel_stats`] (Phases 76d and 76f).
pub const ACKEE_FX_CHANNELS_MINOR: u32 = 51;
/// [`AckeeApi::fx_channel_stats`]'s counts, by index: events written.
pub const ACKEE_CHANNEL_WRITTEN: usize = 0;
/// Events drained into the pool.
pub const ACKEE_CHANNEL_TAKEN: usize = 1;
/// Events dropped for their distance from the camera.
pub const ACKEE_CHANNEL_CULLED: usize = 2;
/// Events dropped for the channel's budget.
pub const ACKEE_CHANNEL_OVER_BUDGET: usize = 3;
/// Particles burst.
pub const ACKEE_CHANNEL_PARTICLES: usize = 4;
/// The first minor version with what text fields and menus needed of Phase 70: the IME's
/// composition and where its candidate window goes ([`AckeeApi::input_composition`],
/// [`AckeeApi::input_ime_area`]), the clipboard ([`AckeeApi::clipboard_get`],
/// [`AckeeApi::clipboard_set`]), the Home, End and Delete keys ([`ACKEE_KEY_HOME`],
/// [`ACKEE_KEY_END`], [`ACKEE_KEY_DELETE`]), styled text ([`AckeeApi::ui_text_styled`]) and
/// switching the running game's language ([`AckeeApi::locale_set`]) (Phases 70c, 70d, 70f).
pub const ACKEE_TEXT_EXTRAS_MINOR: u32 = 51;
/// [`AckeeTextStyle::flags`]: drawn from the multi-channel signed distance field atlas, sharp
/// at any scale, with true outlines and soft shadows (the coverage atlas otherwise).
pub const ACKEE_TEXT_DISTANCE_FIELD: u32 = 1 << 0;
/// Wrapped lines but the last of each paragraph stretched to the width.
pub const ACKEE_TEXT_JUSTIFY: u32 = 1 << 1;
/// Text cut short by `max_lines`, or a line that will not fit the width, ends in "…".
pub const ACKEE_TEXT_ELLIPSIS: u32 = 1 << 2;
/// The first minor version with a leaderboard's rows ([`AckeeApi::leaderboard_request`],
/// [`AckeeApi::leaderboard_count`], [`AckeeApi::leaderboard_entry`]), the store's lobby search
/// ([`AckeeApi::lobby_search`], [`AckeeApi::lobby_search_result`],
/// [`AckeeApi::lobby_search_data`]) and why a server refused this client
/// ([`AckeeApi::net_refusal`]) (Phases 69b and 69c).
pub const ACKEE_ONLINE_EXTRAS_MINOR: u32 = 51;
/// [`AckeeApi::leaderboard_request`]'s ranges: ranks `first` to `last`, from 1 (the best).
pub const ACKEE_SCORES_TOP: i32 = 0;
/// The player's own row, with `before` rows above it and `after` below.
pub const ACKEE_SCORES_AROUND_PLAYER: i32 = 1;
/// The player and their friends.
pub const ACKEE_SCORES_FRIENDS: i32 = 2;
/// [`AckeeLobbyFilter::comparison`]: the lobby's value is at most the filter's (Steam's
/// `ELobbyComparison`).
pub const ACKEE_LOBBY_LESS_OR_EQUAL: i32 = -2;
pub const ACKEE_LOBBY_LESS: i32 = -1;
pub const ACKEE_LOBBY_EQUAL: i32 = 0;
pub const ACKEE_LOBBY_GREATER: i32 = 1;
pub const ACKEE_LOBBY_GREATER_OR_EQUAL: i32 = 2;
pub const ACKEE_LOBBY_NOT_EQUAL: i32 = 3;
/// [`AckeeLobbyQuery::distance`]: as far as the store looks by default; then near, the store's
/// default, far and the whole world (Steam's `ELobbyDistanceFilter`).
pub const ACKEE_LOBBY_DISTANCE_ANY: i32 = -1;
pub const ACKEE_LOBBY_DISTANCE_CLOSE: i32 = 0;
pub const ACKEE_LOBBY_DISTANCE_DEFAULT: i32 = 1;
pub const ACKEE_LOBBY_DISTANCE_FAR: i32 = 2;
pub const ACKEE_LOBBY_DISTANCE_WORLDWIDE: i32 = 3;
/// How many filters an [`AckeeLobbyQuery`] holds.
pub const ACKEE_LOBBY_FILTERS_MAX: usize = 8;
/// The first minor version with gameplay's console variables ([`AckeeApi::cvar_register`],
/// [`AckeeApi::cvar_get_bool`], [`AckeeApi::cvar_get_number`], [`AckeeApi::cvar_get_text`],
/// [`AckeeApi::cvar_set`], [`AckeeApi::cvar_generation`]) and console commands
/// ([`AckeeApi::console_command_register`], [`AckeeApi::console_command_next`],
/// [`AckeeApi::console_print`]) (Phases 85b and 85c).
pub const ACKEE_INSTRUMENTS_MINOR: u32 = 51;
/// The first minor version with the dedicated server's controls (Phases 88c, 88d and 88e):
/// replication groups ([`AckeeApi::net_set_groups`], [`AckeeApi::net_groups`],
/// [`AckeeApi::net_set_client_groups`]), dormancy ([`AckeeApi::net_set_dormant`],
/// [`AckeeApi::net_flush_dormancy`]), spectators ([`AckeeApi::net_set_spectator`]), network
/// replays ([`AckeeApi::net_record_start`], [`AckeeApi::net_record_save`],
/// [`AckeeApi::net_replay_start`], [`AckeeApi::net_replay_seek`],
/// [`AckeeApi::net_replay_set_speed`], [`AckeeApi::net_replay_stop`],
/// [`AckeeApi::net_replay_state`]) and why anti-cheat objected
/// ([`AckeeApi::net_anti_cheat_violation`]); and the field flags `ACKEE_FIELD_REP_SKIP_OWNER`,
/// `ACKEE_FIELD_REP_OWNER_ONLY` and `ACKEE_FIELD_REP_INITIAL_ONLY`.
pub const ACKEE_SERVERS_MINOR: u32 = 51;
/// [`AckeeCvarDesc::kind`]: `true` or `false` (`on`/`off`, `1`/`0`, `yes`/`no` are read too).
pub const ACKEE_CVAR_BOOL: u32 = 0;
/// `auto`, `on` or `off`.
pub const ACKEE_CVAR_SWITCH: u32 = 1;
/// A whole number in `min..=max`.
pub const ACKEE_CVAR_INT: u32 = 2;
/// A number in `min..=max`.
pub const ACKEE_CVAR_FLOAT: u32 = 3;
/// Any text.
pub const ACKEE_CVAR_TEXT: u32 = 4;
/// One of the `|`-separated words of the call's `choices`.
pub const ACKEE_CVAR_CHOICE: u32 = 5;
/// [`AckeeCvarDesc::flags`]: a shipped game honours it too (without, a development variable,
/// which a shipping build refuses from every source).
pub const ACKEE_CVAR_SHIPPING: u32 = 1 << 0;
/// A cheat: the console refuses it in a networked session unless the host allows cheats
/// (`net.allow_cheats`). Also a flag of [`AckeeApi::console_command_register`].
pub const ACKEE_CVAR_CHEAT: u32 = 1 << 1;
/// The first minor version with the game rules of Phase 87 from gameplay: state graphs
/// ([`AckeeApi::state_machine_start`], [`AckeeApi::state_machine_send`],
/// [`AckeeApi::state_machine_state`]), abilities ([`AckeeApi::ability_grant`],
/// [`AckeeApi::ability_revoke`], [`AckeeApi::ability_activate`], [`AckeeApi::ability_cancel`],
/// [`AckeeApi::ability_active`], [`AckeeApi::ability_event`], [`AckeeApi::ability_finish_task`],
/// [`AckeeApi::ability_cue_next`]), gameplay cameras ([`AckeeApi::camera_view_target`],
/// [`AckeeApi::camera_shake`], [`AckeeApi::camera_modifier_add`],
/// [`AckeeApi::camera_modifier_remove`], [`AckeeApi::camera_rig_turn`]), the match and its
/// players ([`AckeeApi::rules_join`], [`AckeeApi::rules_player`], [`AckeeApi::rules_score`],
/// [`AckeeApi::rules_killed`], [`AckeeApi::rules_phase`], [`AckeeApi::pawn_possess`],
/// [`AckeeApi::pawn_of`], [`AckeeApi::persist_set`], [`AckeeApi::persist_get`]), typed records
/// ([`AckeeApi::record_save`], [`AckeeApi::record_load`]), and the senses `ACKEE_SENSE_TEAM`
/// and `ACKEE_SENSE_TOUCH`, which [`AckeeApi::perception_sense`] reports from this version on
/// (Phases 87a-87f).
pub const ACKEE_GAME_RULES_MINOR: u32 = 51;
/// The first minor version with data components, module systems and module resources (Phase
/// 26): [`AckeeModuleExt::data`], [`AckeeModuleExt::systems`] and [`AckeeModuleExt::resources`],
/// and [`AckeeApi::system_query_next`] to [`AckeeApi::command_despawn`]. Modules check
/// [`AckeeApi::abi_minor`] against it; the SDKs do it for you.
pub const ACKEE_DATA_SYSTEMS_MINOR: u32 = 52;
/// The first minor version with [`AckeeApi::pad_steam_input`]: whether a pad is one Steam
/// Input reads, so a game knows from the moment the pad connects that it gets named actions
/// rather than buttons and that Steam draws its prompts. Modules check
/// [`AckeeApi::abi_minor`] against it; the SDKs do it for you.
pub const ACKEE_STEAM_INPUT_MINOR: u32 = 53;
/// The first minor version with a navigation link's ends ([`AckeeApi::nav_link`]): where a
/// `nav_link` entity's link starts and ends, its kind and whether it is switched on, so a game
/// that moves something along a link (a player up a ladder) need not keep the far end in a
/// table of its own (ADR 0153).
pub const ACKEE_NAV_LINK_ENDS_MINOR: u32 = 53;
/// The first minor version with the wall clock ([`AckeeApi::clock_now`], ADR 0153).
pub const ACKEE_CLOCK_MINOR: u32 = 53;
/// [`AckeeNavLink::flags`]: the link can be taken from its end to its start as well.
pub const ACKEE_NAV_LINK_BIDIRECTIONAL: u32 = 1;
/// [`AckeeNavLink::flags`]: the link is switched on ([`AckeeApi::nav_set_link_enabled`]).
pub const ACKEE_NAV_LINK_ENABLED: u32 = 2;
/// [`AckeeNavLink::flags`]: both ends reached the navigation of at least one agent type, so
/// paths can take the link. A link with an end too far from any floor is known and not joined.
pub const ACKEE_NAV_LINK_JOINED: u32 = 4;
/// [`AckeeClock::flags`]: the clock is not the machine's. A run that does not take real time
/// (a headless simulation, a parity run, a test) counts on from a fixed moment by the frames
/// it has run, and a replay answers what its recording answered, so both repeat exactly.
pub const ACKEE_CLOCK_SIMULATED: u32 = 1;
/// The first minor version with runtime meshes ([`AckeeApi::mesh_create`] to
/// [`AckeeApi::mesh_set_of`], ADR 0154): geometry and materials gameplay makes while the game
/// runs, worn by ordinary entities, drawn, shadowed and culled as an imported mesh is.
pub const ACKEE_RUNTIME_MESHES_MINOR: u32 = 54;
/// [`AckeeApi::mesh_spawn`] and [`AckeeApi::mesh_set_of`]: the entity gets a fixed triangle
/// collider of the mesh too, so raycasts and bodies hit it; made again when the mesh changes.
pub const ACKEE_MESH_COLLIDER: u32 = 1;
/// [`AckeeMaterialDesc::flags`]: back faces are drawn too.
pub const ACKEE_MATERIAL_DOUBLE_SIDED: u32 = 1;
/// [`AckeeMaterialDesc::flags`]: the surface casts no shadow (paint on a road, a decal).
pub const ACKEE_MATERIAL_NO_SHADOWS: u32 = 2;
/// The first minor version with runtime terraforming ([`AckeeApi::terrain_sculpt`],
/// [`AckeeApi::terrain_flatten_path`] and [`AckeeApi::terrain_paint`], ADR 0155): gameplay
/// changes a terrain's ground while the game runs.
pub const ACKEE_TERRAFORM_MINOR: u32 = 55;
/// [`AckeeTerrainSculpt::tool`]: lifts the ground by `amount` metres at the centre.
pub const ACKEE_SCULPT_RAISE: u32 = 0;
/// [`AckeeTerrainSculpt::tool`]: sinks the ground by `amount` metres at the centre.
pub const ACKEE_SCULPT_LOWER: u32 = 1;
/// [`AckeeTerrainSculpt::tool`]: blends the ground toward its neighbours' mean by `amount`
/// (0 to 1).
pub const ACKEE_SCULPT_SMOOTH: u32 = 2;
/// [`AckeeTerrainSculpt::tool`]: blends the ground toward `target_height` by `amount` (0 to 1;
/// 1 sets it).
pub const ACKEE_SCULPT_FLATTEN: u32 = 3;
/// [`AckeeTerrainSculpt::tool`]: adds value noise of up to `amount` metres, `noise_size`
/// metres across.
pub const ACKEE_SCULPT_NOISE: u32 = 4;
/// Terraforming flags: painted trees standing on the changed ground are removed.
pub const ACKEE_TERRAIN_CLEAR_TREES: u32 = 1;
/// Terraforming flags: grass density on the changed ground drops to zero.
pub const ACKEE_TERRAIN_CLEAR_GRASS: u32 = 2;
/// The first minor version with rules ([`AckeeApi::rule_count`] to
/// [`AckeeApi::rule_set_enabled`], and [`AckeeSystemInfo::replaces`], ADR 0156): every named
/// system of the schedule, the engine's and the modules', is a rule that gameplay can switch
/// off or replace with a system of its own.
pub const ACKEE_RULES_MINOR: u32 = 56;

/// The first minor version where engine components publish schemas and more of them are query
/// terms (ABI 1.57, ADR 0157): `Velocity`, `PointLight`, `SpotLight`, `DirectionalLight` and
/// `Camera`, with [`AckeeApi::engine_component_count`] and the calls after it.
pub const ACKEE_ENGINE_DATA_MINOR: u32 = 57;
/// The first minor version where a system can run on a trigger instead of every time its stage
/// does (ABI 1.58, ADR 0158): [`AckeeSystemInfo::trigger`], with [`AckeeApi::event_send`] and the
/// calls after it.
pub const ACKEE_TRIGGERS_MINOR: u32 = 58;
/// [`AckeeSystemInfo::trigger`]: the system runs every time its stage does.
pub const ACKEE_TRIGGER_EVERY_RUN: u32 = 0;
/// [`AckeeSystemInfo::trigger`]: it runs when the event its subject names was raised since it
/// last ran.
pub const ACKEE_TRIGGER_ON_EVENT: u32 = 1;
/// [`AckeeSystemInfo::trigger`]: it runs when its subject, a component, changed on some entity (or
/// was added to one) since it last ran.
pub const ACKEE_TRIGGER_ON_CHANGED: u32 = 2;
/// [`AckeeSystemInfo::trigger`]: it runs when its subject was added to some entity since it last
/// ran.
pub const ACKEE_TRIGGER_ON_ADDED: u32 = 3;
/// [`AckeeSystemInfo::trigger`]: it runs when its subject was removed from some entity, or an
/// entity with it was despawned, since it last ran.
pub const ACKEE_TRIGGER_ON_REMOVED: u32 = 4;
/// The first minor version where a module offers functions that rules declared in a scene's rules
/// file call by name (ABI 1.59, ADR 0159): [`AckeeModuleExt::functions`].
pub const ACKEE_RULE_FUNCTIONS_MINOR: u32 = 59;
/// The first minor version with holes in terrain, tunnels and the underground view (ABI 1.60,
/// ADR 0160): [`AckeeApi::terrain_cut_holes`] to [`AckeeApi::terrain_set_xray`].
pub const ACKEE_TUNNELS_MINOR: u32 = 60;
/// [`AckeeApi::terrain_tunnel_create`]'s flags: the tunnel has no collider.
pub const ACKEE_TUNNEL_NO_COLLIDER: u32 = 1;
/// The first minor version with water that is poured, raised, drained and changed while the game
/// runs (ABI 1.61, ADR 0161): [`AckeeApi::water_fill`] to [`AckeeApi::water_keep_out`].
pub const ACKEE_WATER_BODIES_MINOR: u32 = 61;
/// The first minor version with roads and junctions, heightmaps laid on a running terrain, checks
/// of ground to build on, data overlays and the world's bounds (ABI 1.62, ADR 0162):
/// [`AckeeApi::road_build`] to [`AckeeApi::world_bounds`].
pub const ACKEE_WORLD_EDITING_MINOR: u32 = 62;
/// [`AckeeRoadDesc::flags`] and [`AckeeApi::road_junction_build`]'s flags: it has no collider.
pub const ACKEE_ROAD_NO_COLLIDER: u32 = 1 << 0;
/// [`AckeeRoadDesc::flags`] and [`AckeeApi::road_junction_build`]'s flags: the ground under it is
/// levelled first, and its trees and grass cleared.
pub const ACKEE_ROAD_LEVEL_GROUND: u32 = 1 << 1;
/// [`AckeeGroundReport::flags`]: some of the area is off every terrain.
pub const ACKEE_GROUND_OFF_TERRAIN: u32 = 1 << 0;
/// [`AckeeGroundReport::flags`]: some of it is steeper than `max_slope`.
pub const ACKEE_GROUND_STEEP: u32 = 1 << 1;
/// [`AckeeGroundReport::flags`]: some of it is under water.
pub const ACKEE_GROUND_UNDER_WATER: u32 = 1 << 2;
/// [`AckeeGroundReport::flags`]: some of it is a hole.
pub const ACKEE_GROUND_HOLE: u32 = 1 << 3;
/// [`AckeeGroundReport::flags`]: a solid collider stands in it.
pub const ACKEE_GROUND_BLOCKED: u32 = 1 << 4;
/// [`AckeeGroundReport::flags`]: some of it is outside the world's bounds.
pub const ACKEE_GROUND_OUT_OF_BOUNDS: u32 = 1 << 5;
/// [`AckeeOverlayDesc::flags`]: values are blended between cells, not one colour to a cell.
pub const ACKEE_OVERLAY_SMOOTH: u32 = 1 << 0;
/// The first minor version with lanes and traffic (ABI 1.63, ADR 0164): [`AckeeApi::lane_add`] to
/// [`AckeeApi::traffic_set_physics`].
pub const ACKEE_TRAFFIC_MINOR: u32 = 63;
/// [`AckeeRoadLanes::flags`]: traffic keeps to the left of a road, not the right.
pub const ACKEE_LANES_KEEP_LEFT: u32 = 1 << 0;
/// [`AckeeLaneState::flags`]: drivers may enter it.
pub const ACKEE_LANE_OPEN: u32 = 1 << 0;
/// [`AckeeLaneState::flags`]: it is a way over a junction, laid by `lane_connect`.
pub const ACKEE_LANE_CONNECTOR: u32 = 1 << 1;
/// [`AckeeTrafficDriverDesc::flags`]: once it has arrived it is out of others' way, as if parked.
pub const ACKEE_TRAFFIC_PULL_OVER: u32 = 1 << 0;
/// [`AckeeTrafficDriverData::state`]: it stands where it was sent.
pub const ACKEE_TRAFFIC_ARRIVED: u32 = 1 << 0;
/// [`AckeeTrafficDriverData::state`]: it waits for its turn, a closed lane or room to go on to.
pub const ACKEE_TRAFFIC_WAITING: u32 = 1 << 1;
/// [`AckeeTrafficDriverData::state`]: no way leads to where it was sent, or its lane has gone.
pub const ACKEE_TRAFFIC_LOST: u32 = 1 << 2;
/// [`AckeeTrafficDriverData::state`]: the physics moves it, as a vehicle near a camera.
pub const ACKEE_TRAFFIC_PHYSICAL: u32 = 1 << 3;
/// [`AckeeTrafficDriverData::state`]: it pulls over where it arrives.
pub const ACKEE_TRAFFIC_PULLS_OVER: u32 = 1 << 4;
/// The first minor version with things built from parts, and liveries (ABI 1.67, ADR 0168):
/// [`AckeeApi::assembly_fit`] to [`AckeeApi::livery_remove`].
pub const ACKEE_ASSEMBLY_MINOR: u32 = 67;
/// What [`AckeeApi::assembly_fit`] answers: it is on.
pub const ACKEE_FIT_OK: u32 = 0;
/// There is no such place, or no more room.
pub const ACKEE_FIT_NO_PLACE: u32 = 1;
/// Another kind of part goes there.
pub const ACKEE_FIT_WRONG_KIND: u32 = 2;
/// The part's file cannot be used; the log says why.
pub const ACKEE_FIT_NO_PART: u32 = 3;
/// There is no such entity.
pub const ACKEE_FIT_NO_ENTITY: u32 = 4;
/// The fields of [`AckeeApi::assembly_place_text`]: the file of the part there, its name, its kind,
/// and what the place takes, one to a line.
pub const ACKEE_PLACE_PART: u32 = 0;
pub const ACKEE_PLACE_NAME: u32 = 1;
pub const ACKEE_PLACE_KIND: u32 = 2;
pub const ACKEE_PLACE_TAKES: u32 = 3;
/// What [`AckeeApi::assembly_export`] writes: all of it, or what was tuned.
pub const ACKEE_ASSEMBLY_WHOLE: u32 = 0;
pub const ACKEE_ASSEMBLY_TUNING: u32 = 1;
/// The most points [`AckeeApi::assembly_sample`] gives.
pub const ACKEE_ASSEMBLY_SAMPLES: u32 = 4096;
/// [`AckeeLiveryLayer::way`]: onto what is in its box and faces it; that and the far side, turned to
/// be read from there; straight by the mesh's texture coordinates.
pub const ACKEE_LAYER_PROJECTED: u32 = 0;
pub const ACKEE_LAYER_THROUGH: u32 = 1;
pub const ACKEE_LAYER_FLAT: u32 = 2;
/// The first minor version with vehicle dynamics, driving lines, drivers and dents (ABI 1.66, ADR
/// 0167): [`AckeeApi::vehicle_set_controls`] to [`AckeeApi::deform_part_off`].
pub const ACKEE_DYNAMICS_MINOR: u32 = 66;
/// [`AckeeVehicleControls::gear`]: whichever the gearbox chooses.
pub const ACKEE_GEAR_ANY: i32 = i32::MIN;
/// The wheel of [`AckeeApi::vehicle_set_tyre`] and [`AckeeApi::vehicle_tyre_set_condition`] that is
/// every wheel.
pub const ACKEE_ALL_WHEELS: u32 = u32::MAX;
/// [`AckeeDrivetrainData::gearbox`]: it changes gear for itself.
pub const ACKEE_GEARBOX_AUTOMATIC: u32 = 0;
/// [`AckeeDrivetrainData::gearbox`]: gears are asked for, and the clutch works itself.
pub const ACKEE_GEARBOX_SEQUENTIAL: u32 = 1;
/// [`AckeeDrivetrainData::gearbox`]: gears are asked for with the clutch down.
pub const ACKEE_GEARBOX_MANUAL: u32 = 2;
/// The first minor version with networks of roads (ABI 1.65, ADR 0166):
/// [`AckeeApi::road_network_load`] to [`AckeeApi::road_network_lanes`].
pub const ACKEE_ROAD_NETWORKS_MINOR: u32 = 65;
/// The first minor version with building tools and players' content (ABI 1.64, ADR 0165):
/// [`AckeeApi::place_cast`] to [`AckeeApi::workshop_open`].
pub const ACKEE_BUILDING_MINOR: u32 = 64;
/// [`AckeePlaceRules::flags`]: it stands along the surface, not upright.
pub const ACKEE_PLACE_ALIGN: u32 = 1 << 0;
/// [`AckeePlacement::flags`]: it was moved onto the grid.
pub const ACKEE_PLACED_ON_GRID: u32 = 1 << 0;
/// [`AckeePlacement::flags`]: it was put on a snap point, [`AckeePlacement::snapped`]'s.
pub const ACKEE_PLACED_ON_POINT: u32 = 1 << 1;
/// [`AckeePlacement::flags`]: a solid collider stands where it would.
pub const ACKEE_PLACED_BLOCKED: u32 = 1 << 2;
/// [`AckeePlacement::flags`]: the surface is steeper than the rules take.
pub const ACKEE_PLACED_TOO_STEEP: u32 = 1 << 3;
/// [`AckeePlacement::flags`]: it is outside the world's bounds.
pub const ACKEE_PLACED_OUT_OF_BOUNDS: u32 = 1 << 4;
/// [`AckeeGateDesc::flags`]: passes count only along the gate's forward (its -Z).
pub const ACKEE_GATE_ONE_WAY: u32 = 1 << 0;
/// [`AckeeGatePass::flags`]: it was passed against its forward.
pub const ACKEE_GATE_BACKWARDS: u32 = 1 << 0;
/// [`AckeeGatePass::flags`]: it was the gate that came next.
pub const ACKEE_GATE_IN_ORDER: u32 = 1 << 1;
/// [`AckeeGatePass::flags`]: it ended a round.
pub const ACKEE_GATE_ROUND: u32 = 1 << 2;
/// [`AckeeApi::content_text`]: what its maker calls it.
pub const ACKEE_CONTENT_TITLE: u32 = 0;
/// [`AckeeApi::content_text`]: what the game calls this sort of content.
pub const ACKEE_CONTENT_KIND: u32 = 1;
/// [`AckeeApi::content_text`]: its own version.
pub const ACKEE_CONTENT_VERSION: u32 = 2;
/// [`AckeeApi::content_text`]: who made it.
pub const ACKEE_CONTENT_AUTHOR: u32 = 3;
/// [`AckeeApi::content_text`]: what its maker says of it.
pub const ACKEE_CONTENT_DESCRIPTION: u32 = 4;
/// [`AckeeApi::content_text`]: 16 hexadecimal digits that are the same for the same files.
pub const ACKEE_CONTENT_HASH: u32 = 5;
/// [`AckeeApi::content_text`]: the prefab to spawn once it is in use.
pub const ACKEE_CONTENT_PREFAB: u32 = 6;
/// [`AckeeApi::content_text`]: the text it was saved with.
pub const ACKEE_CONTENT_DATA: u32 = 7;
/// [`AckeeApi::workshop_publish`]: who sees it: everyone, the player's friends, or the player.
pub const ACKEE_WORKSHOP_PUBLIC: u32 = 0;
pub const ACKEE_WORKSHOP_FRIENDS: u32 = 1;
pub const ACKEE_WORKSHOP_PRIVATE: u32 = 2;
/// [`AckeeWorkshopStatus::state`]: nothing was published yet.
pub const ACKEE_WORKSHOP_IDLE: u32 = 0;
/// [`AckeeWorkshopStatus::state`]: it is on its way.
pub const ACKEE_WORKSHOP_WORKING: u32 = 1;
/// [`AckeeWorkshopStatus::state`]: it is published, as [`AckeeWorkshopStatus::item`].
pub const ACKEE_WORKSHOP_DONE: u32 = 2;
/// [`AckeeWorkshopStatus::state`]: the store refused it.
pub const ACKEE_WORKSHOP_FAILED: u32 = 3;
/// [`AckeeWorkshopStatus::state`]: as done, but nobody else sees it until the player accepts the
/// store's Workshop agreement, on the item's page.
pub const ACKEE_WORKSHOP_NEEDS_AGREEMENT: u32 = 4;
/// [`AckeeWorkshopItem::flags`]: its files are here, and [`AckeeApi::content_name`] lists it.
pub const ACKEE_WORKSHOP_INSTALLED: u32 = 1 << 0;
/// [`AckeeWorkshopItem::flags`]: it, or a newer version of it, is being fetched.
pub const ACKEE_WORKSHOP_FETCHING: u32 = 1 << 1;
/// The most bytes [`AckeeApi::event_send`] carries.
pub const ACKEE_EVENT_MAX_DATA: u32 = 4096;
/// [`AckeeComponentSchema::flags`]: systems may write it.
pub const ACKEE_COMPONENT_WRITABLE: u32 = 1 << 0;
/// [`AckeeComponentSchema::flags`]: commands may insert it.
pub const ACKEE_COMPONENT_INSERTABLE: u32 = 1 << 1;
/// [`AckeeApi::rule_state`] and [`AckeeApi::rule_stage`]: no rule has that name.
pub const ACKEE_RULE_UNKNOWN: i32 = -1;
/// [`AckeeApi::rule_state`]: the rule is switched off.
pub const ACKEE_RULE_OFF: i32 = 0;
/// [`AckeeApi::rule_state`]: the rule runs.
pub const ACKEE_RULE_ON: i32 = 1;
/// [`AckeeApi::rule_state`]: a module system runs in the rule's place.
pub const ACKEE_RULE_REPLACED: i32 = 2;
/// [`AckeeSystemInfo::stage`]: input and per-frame setup, before the fixed steps.
pub const ACKEE_STAGE_PRE_UPDATE: u32 = 0;
/// Once per fixed simulation step, before physics, beside `on_fixed_tick`.
pub const ACKEE_STAGE_FIXED_UPDATE: u32 = 1;
/// Once per frame, beside `on_tick`.
pub const ACKEE_STAGE_UPDATE: u32 = 2;
/// After the frame's gameplay, with transforms propagated.
pub const ACKEE_STAGE_POST_UPDATE: u32 = 3;
/// [`AckeeTermInfo::access`]: the column is handed out for reading.
pub const ACKEE_TERM_READ: u32 = 0;
/// The column is handed out for writing, and every row handed out is stamped changed.
pub const ACKEE_TERM_WRITE: u32 = 1;
/// Only entities that have the component; no column.
pub const ACKEE_TERM_WITH: u32 = 2;
/// Only entities that do not have the component.
pub const ACKEE_TERM_WITHOUT: u32 = 3;
/// Only rows whose component was added since the system last ran; no column.
pub const ACKEE_TERM_ADDED: u32 = 4;
/// Only rows whose component was added or changed since the system last ran; no column.
pub const ACKEE_TERM_CHANGED: u32 = 5;
/// The column is handed out for writing, and only the rows passed to
/// [`AckeeApi::system_mark_changed`] are stamped changed.
pub const ACKEE_TERM_WRITE_MARKED: u32 = 6;
/// [`AckeeSystemInfo::flags`]: the first query's chunks are split across the engine's workers
/// at fixed boundaries and `run` is called once per piece, at once on several threads. The
/// other queries may only read, and the resources too.
pub const ACKEE_SYSTEM_PARALLEL: u32 = 1 << 0;
/// The system runs alone, on the main thread, with the whole engine API. Without it, a system
/// gets the calls a parallel tick gets, and none that names an entity.
pub const ACKEE_SYSTEM_MAIN_THREAD: u32 = 1 << 1;
/// The system queues commands ([`AckeeApi::command_spawn`] to [`AckeeApi::command_despawn`]).
pub const ACKEE_SYSTEM_COMMANDS: u32 = 1 << 2;
/// A fixed-update system that runs again during a client's re-simulation, over the entities the
/// client predicts only.
pub const ACKEE_SYSTEM_PREDICTED: u32 = 1 << 3;
/// [`AckeeDataInfo::flags`] of a module resource: replicated from the server as a whole.
pub const ACKEE_DATA_REPLICATED: u32 = 1 << 0;
/// [`AckeeDataInfo::flags`] of a module resource: kept across scene changes, as the match and
/// the named persistent values are (Phase 87d, added before 1.52 shipped). Without it a scene
/// change resets the resource to its defaults, as it clears the globals; a save sets either.
pub const ACKEE_DATA_PERSISTENT: u32 = 1 << 1;
/// [`AckeeApi::ability_activate`]: it activated (its id is written).
pub const ACKEE_ABILITY_OK: i32 = 0;
/// The call was refused (a parallel tick, text that is not UTF-8).
pub const ACKEE_ABILITY_REFUSED: i32 = -1;
/// The entity was not granted it.
pub const ACKEE_ABILITY_NOT_GRANTED: i32 = 1;
/// It is running already.
pub const ACKEE_ABILITY_ACTIVE: i32 = 2;
/// The entity's tags do not match the ability's `required`.
pub const ACKEE_ABILITY_MISSING_TAGS: i32 = 3;
/// The entity carries one of the ability's `blocked` tags.
pub const ACKEE_ABILITY_BLOCKED_BY_TAGS: i32 = 4;
/// Its cooldown is in force.
pub const ACKEE_ABILITY_ON_COOLDOWN: i32 = 5;
/// Its cost would take an attribute below zero.
pub const ACKEE_ABILITY_CANNOT_AFFORD: i32 = 6;
/// Its cost or cooldown effect does not load.
pub const ACKEE_ABILITY_MISSING_EFFECT: i32 = 7;
/// [`AckeeApi::camera_view_target`]'s blend: at an even pace.
pub const ACKEE_CAMERA_BLEND_LINEAR: u32 = 0;
/// Slow at both ends (smoothstep).
pub const ACKEE_CAMERA_BLEND_EASE_IN_OUT: u32 = 1;
/// Fast, then slow.
pub const ACKEE_CAMERA_BLEND_EASE_OUT: u32 = 2;
/// [`AckeeApi::rules_join`]'s answer when there is no match, and [`AckeeApi::rules_killed`]'s
/// `by` for a death nobody caused is -1.
pub const ACKEE_RULES_NO_PLAYER: u32 = u32::MAX;
/// [`AckeeApi::rules_phase`]: there is no match.
pub const ACKEE_MATCH_NONE: u32 = 0;
/// Waiting for enough players.
pub const ACKEE_MATCH_WAITING: u32 = 1;
/// Warming up.
pub const ACKEE_MATCH_WARMUP: u32 = 2;
/// Playing.
pub const ACKEE_MATCH_PLAYING: u32 = 3;
/// Over: a winner or a draw.
pub const ACKEE_MATCH_ENDED: u32 = 4;
/// [`AckeePersistValue::kind`]: nothing (to [`AckeeApi::persist_set`], forget the value).
pub const ACKEE_PERSIST_NONE: u32 = 0;
/// `boolean`.
pub const ACKEE_PERSIST_BOOL: u32 = 1;
/// `integer`.
pub const ACKEE_PERSIST_INT: u32 = 2;
/// `number`.
pub const ACKEE_PERSIST_FLOAT: u32 = 3;
/// Text, passed and read beside the struct.
pub const ACKEE_PERSIST_TEXT: u32 = 4;
/// [`AckeeRecordField::type_`]: `boolean`.
pub const ACKEE_RECORD_BOOL: u32 = 0;
/// `integer`.
pub const ACKEE_RECORD_INT: u32 = 1;
/// `number`.
pub const ACKEE_RECORD_FLOAT: u32 = 2;
/// The field's text.
pub const ACKEE_RECORD_TEXT: u32 = 3;
/// A list of texts: the field's text, one item a line (an item holds no line break).
pub const ACKEE_RECORD_TEXT_LIST: u32 = 4;
/// The first minor version with the mix desk of Phase 83 from gameplay: control buses
/// ([`AckeeApi::audio_control_set`], [`AckeeApi::audio_control_gate`],
/// [`AckeeApi::audio_control_get`]), any sound on the beat ([`AckeeApi::sound_play_quantized`]),
/// a positional sound's shape ([`AckeeApi::sound_shape_set`]), the logarithmic law and the
/// project's attenuation curves for [`AckeeSoundSpatial::rolloff`]
/// ([`ACKEE_ROLLOFF_LOGARITHMIC`], [`ACKEE_ROLLOFF_CURVE_BASE`], [`AckeeApi::audio_curve_find`]),
/// binaural sound for headphones ([`AckeeApi::audio_hrtf_set`], [`AckeeApi::audio_hrtf_get`])
/// and middleware ([`AckeeApi::audio_middleware_post`], [`AckeeApi::audio_middleware_stop`],
/// [`AckeeApi::audio_middleware_parameter`]) (Phases 83c, 83d and 83e).
pub const ACKEE_MIX_DESK_MINOR: u32 = 51;
/// The first minor version with an entity's spline at run time (its `spline` section's curve,
/// in the world): [`AckeeApi::spline_sample`], [`AckeeApi::spline_length`] and
/// [`AckeeApi::spline_nearest`] (Phase 78b).
pub const ACKEE_SPLINES_MINOR: u32 = 51;
/// The first minor version with Phase 80's tools for animators from gameplay: a clip's float
/// curve ([`AckeeApi::animation_curve`]), whether a notify state is open
/// ([`AckeeApi::animation_notify_active`]), linked layers ([`AckeeApi::animation_link_layer`],
/// [`AckeeApi::animation_unlink_layer`]), warping root motion to a target
/// ([`AckeeApi::animation_warp_target`], [`AckeeApi::animation_clear_warp`]), the first
/// motion-matching node's choice ([`AckeeApi::animation_match_state`]), and whether an entity
/// can play a clip ([`AckeeApi::animation_has_clip`], Phase 91) (Phases 80a, 80c, 80e, 80f).
pub const ACKEE_ANIMATORS_MINOR: u32 = 51;
/// The first minor version with runtime procedural volumes from gameplay (Phases 79c and 79d):
/// [`AckeeApi::procedural_cells`], [`AckeeApi::procedural_request_cells`],
/// [`AckeeApi::procedural_follow_sources`], [`AckeeApi::procedural_instances_near`],
/// [`AckeeApi::procedural_point_key`] and [`AckeeApi::procedural_remove`].
pub const ACKEE_PROCEDURAL_MINOR: u32 = 51;
/// The first minor version with [`AckeeApi::prefab_spawn_with`]: a prefab spawned with
/// gameplay components' fields set before their first tick (Phase 91).
pub const ACKEE_SPAWN_WITH_MINOR: u32 = 51;
/// The first minor version with Phase 81's cinematics from gameplay: pausing, seeking and
/// binding a sequence ([`AckeeApi::sequence_pause`], [`AckeeApi::sequence_seek`],
/// [`AckeeApi::sequence_bind`]), playing one shot ([`AckeeApi::sequence_play_shot`]), the fade
/// ([`AckeeApi::sequence_fade`]), cinematic rigs ([`AckeeApi::cine_camera_set`],
/// [`AckeeApi::cine_camera_get`], [`AckeeApi::cine_camera_look_at`],
/// [`AckeeApi::cine_camera_focus_on`]) and the take recorder ([`AckeeApi::take_record_start`],
/// [`AckeeApi::take_record_stop`]).
pub const ACKEE_CINEMATICS_MINOR: u32 = 51;
/// The first minor version with Phase 82's UI designer from gameplay: text assets and how often
/// they changed ([`AckeeApi::asset_read_text`], [`AckeeApi::asset_generation`]), what the SDKs'
/// `Ui::load` and `Ui::reload_if_changed` read layouts with, and layouts the engine holds, lays
/// out and draws for code that cannot hold an SDK object ([`AckeeApi::ui_layout_open`] ..
/// [`AckeeApi::ui_layout_fired`]) on a stack of screens ([`AckeeApi::ui_screen_push`],
/// [`AckeeApi::ui_screen_pop`], [`AckeeApi::ui_screen_top`], [`AckeeApi::ui_screens_draw`]).
pub const ACKEE_UI_DESIGNER_MINOR: u32 = 51;
/// The first minor version with the window's low latency mode from gameplay (NVIDIA Reflex,
/// ADR 0126): the technology it would run on and why there is none
/// ([`AckeeApi::low_latency_technology`], [`AckeeApi::low_latency_reason`]), the mode asked for
/// ([`AckeeApi::low_latency_set`], [`AckeeApi::low_latency_get`]) and the latency figures
/// ([`AckeeApi::latency_report`]). Added on 2026-11-09, before 1.51 shipped.
pub const ACKEE_LOW_LATENCY_MINOR: u32 = 51;
/// [`AckeeApi::asset_read_text`]'s answer for a file that is not there or not UTF-8.
pub const ACKEE_ASSET_MISSING: usize = -1isize as usize;
/// A low latency mode ([`AckeeApi::low_latency_set`], [`AckeeApi::low_latency_get`],
/// ABI 1.51): off, the GPU's driver does not pace frames.
pub const ACKEE_LOW_LATENCY_OFF: u32 = 0;
/// The driver starts each frame just in time for the GPU.
pub const ACKEE_LOW_LATENCY_ON: u32 = 1;
/// As [`ACKEE_LOW_LATENCY_ON`], and the GPU keeps its clocks up while it waits for a CPU-bound
/// game, at some cost in power.
pub const ACKEE_LOW_LATENCY_BOOST: u32 = 2;
/// [`AckeeApi::low_latency_technology`]'s answer (ABI 1.51) where the window has no low latency
/// mode.
pub const ACKEE_LATENCY_TECH_NONE: u32 = 0;
/// NVIDIA Reflex.
pub const ACKEE_LATENCY_TECH_NVIDIA_REFLEX: u32 = 1;
/// A cinematic rig's keyable numbers ([`AckeeApi::cine_camera_set`], ABI 1.51), the
/// `CineCamera` fields a sequence keys: where along its rail it is, 0 to 1 (`rail_position`).
pub const ACKEE_CINE_RAIL: u32 = 0;
/// The crane's turn about the vertical, degrees (`crane_yaw`).
pub const ACKEE_CINE_CRANE_YAW: u32 = 1;
/// The crane's lift, degrees above the horizontal (`crane_lift`).
pub const ACKEE_CINE_CRANE_LIFT: u32 = 2;
/// The crane's arm, metres (`crane_arm`).
pub const ACKEE_CINE_CRANE_ARM: u32 = 3;
/// Metres added to the focus distance (`focus_offset`).
pub const ACKEE_CINE_FOCUS_OFFSET: u32 = 4;
/// The handheld shake's scale, 1 as rigged (`shake_scale`).
pub const ACKEE_CINE_SHAKE: u32 = 5;
/// [`AckeeSoundShape::kind`]: a point (the shape a sound has until one is set).
pub const ACKEE_SOUND_SHAPE_POINT: u32 = 0;
/// A ball of `radius` metres round the sound: full volume inside, heard from its surface.
pub const ACKEE_SOUND_SHAPE_SPHERE: u32 = 1;
/// A box of `half_extents` turned by `rotation`, centred on the sound.
pub const ACKEE_SOUND_SHAPE_BOX: u32 = 2;
/// A capsule: a segment `half_height` either way along `rotation`'s Y, `radius` round it.
pub const ACKEE_SOUND_SHAPE_CAPSULE: u32 = 3;
/// A point facing `forward`: full volume within `inner_degrees` (the whole cone's angle),
/// `outer_gain` beyond `outer_degrees`, eased between.
pub const ACKEE_SOUND_SHAPE_CONE: u32 = 4;
/// [`AckeeApi::crowd_agent_add`]'s answer when the entity is not a walking crowd.
pub const ACKEE_NO_CROWD_AGENT: u32 = u32::MAX;
/// [`AckeeApi::vat_add_member`]'s answer when the entity is not a crowd.
pub const ACKEE_NO_MEMBER: u32 = u32::MAX;
/// [`AckeeApi::voice_set_mode`]: the microphone sends while the voice is louder than a
/// threshold, and a moment after.
pub const ACKEE_TALK_VOICE_ACTIVITY: u32 = 0;
/// It sends while push-to-talk is held ([`AckeeApi::voice_set_push_to_talk`]).
pub const ACKEE_TALK_PUSH_TO_TALK: u32 = 1;
/// It never sends.
pub const ACKEE_TALK_OFF: u32 = 2;
/// [`AckeeConnectionEvent::kind`], on a server: a client's connection dropped and its seat is
/// kept for it to rejoin.
pub const ACKEE_CONNECTION_AWAY: u32 = 1;
/// A client came back to its seat under a new id: `client` was its id, `new_client` is. On a
/// client, this machine did.
pub const ACKEE_CONNECTION_REJOINED: u32 = 2;
/// On a client: the server was lost, and it is trying to get back.
pub const ACKEE_CONNECTION_LOST: u32 = 3;
/// On a client: the listen server's host left, and it is going to the client taking over
/// (`client`).
pub const ACKEE_CONNECTION_HOST_LEFT: u32 = 4;
/// The listen server's host left and this machine took over as the host.
pub const ACKEE_CONNECTION_BECAME_HOST: u32 = 5;
/// The most local players at once.
pub const ACKEE_MAX_LOCAL_PLAYERS: u32 = 4;
/// [`AckeePlayerEvent::kind`]: a player joined with a device.
pub const ACKEE_PLAYER_JOINED: u32 = 1;
/// A player's pad went.
pub const ACKEE_PLAYER_LOST: u32 = 2;
/// A player's pad came back.
pub const ACKEE_PLAYER_RETURNED: u32 = 3;
/// A player was removed; those after them moved down one.
pub const ACKEE_PLAYER_LEFT: u32 = 4;
/// [`AckeeApi::pad_capabilities`]: a gyroscope and an accelerometer.
pub const ACKEE_PAD_CAP_MOTION: u32 = 1;
/// Triggers that push back.
pub const ACKEE_PAD_CAP_ADAPTIVE_TRIGGERS: u32 = 2;
/// Voice-coil haptics.
pub const ACKEE_PAD_CAP_HD_HAPTICS: u32 = 4;
/// [`AckeeTriggerEffect::kind`]: the trigger moves freely.
pub const ACKEE_TRIGGER_OFF: u32 = 0;
/// Resists from `start` on.
pub const ACKEE_TRIGGER_FEEDBACK: u32 = 1;
/// Resists between `start` and `end`, then gives.
pub const ACKEE_TRIGGER_WEAPON: u32 = 2;
/// Buzzes from `start` on at `frequency`.
pub const ACKEE_TRIGGER_VIBRATION: u32 = 3;
/// [`AckeeApi::tile_get`]'s answer for an empty cell, or a map or layer that isn't there.
pub const ACKEE_NO_TILE: u32 = u32::MAX;
/// [`AckeeApi::character2d_move`]'s answer: the entity is a 2D character and moved.
pub const ACKEE_MOVE2D_MOVED: u32 = 1;
/// [`AckeeApi::character2d_move`]'s answer: it stands on something after the move.
pub const ACKEE_MOVE2D_GROUNDED: u32 = 2;
/// [`AckeeApi::skeleton2d_event`]'s kind: a named event (a footstep, a hit frame).
pub const ACKEE_SKELETON_EVENT_EVENT: i32 = 0;
/// A sound to play, by name.
pub const ACKEE_SKELETON_EVENT_SOUND: i32 = 1;
/// [`AckeeApi::grid_cell_state`]: no grid, or the partition has no such cell.
pub const ACKEE_GRID_CELL_NONE: i32 = -1;
/// The grid has not asked for the cell: it is out of every source's reach.
pub const ACKEE_GRID_CELL_IDLE: i32 = 0;
/// Being read on the I/O workers, or its preload still decoding.
pub const ACKEE_GRID_CELL_LOADING: i32 = 1;
/// Read and decoded, waiting to be due.
pub const ACKEE_GRID_CELL_LOADED: i32 = 2;
/// In the world.
pub const ACKEE_GRID_CELL_IN_WORLD: i32 = 3;

/// [`AckeeTableCell::kind`]: there is no such cell.
pub const ACKEE_CELL_NONE: u32 = 0;
/// A whole number, in [`AckeeTableCell::int_value`] (and `float_value`).
pub const ACKEE_CELL_INT: u32 = 1;
/// A number, in [`AckeeTableCell::float_value`].
pub const ACKEE_CELL_FLOAT: u32 = 2;
/// True or false, as 1 or 0 in both values.
pub const ACKEE_CELL_BOOL: u32 = 3;
/// Text (or an asset path): read it with [`AckeeApi::table_text`].
pub const ACKEE_CELL_TEXT: u32 = 4;

/// [`AckeeWeatherSample::kind`] (with `ACKEE_PRECIPITATION_RAIN` and `_SNOW` from ABI 1.15):
/// sleet, half-melted snow.
pub const ACKEE_PRECIPITATION_SLEET: u32 = 3;
/// Hail, from a storm tower.
pub const ACKEE_PRECIPITATION_HAIL: u32 = 4;
/// Dust or sand on the wind.
pub const ACKEE_PRECIPITATION_DUST: u32 = 5;
/// Volcanic ash.
pub const ACKEE_PRECIPITATION_ASH: u32 = 6;

/// [`AckeeSeason::season`]: spring.
pub const ACKEE_SEASON_SPRING: u32 = 0;
pub const ACKEE_SEASON_SUMMER: u32 = 1;
pub const ACKEE_SEASON_AUTUMN: u32 = 2;
pub const ACKEE_SEASON_WINTER: u32 = 3;

/// [`AckeeApi::perception_sense`]: the agent does not remember the source.
pub const ACKEE_SENSE_NONE: u32 = 0;
/// It last heard it.
pub const ACKEE_SENSE_HEARING: u32 = 1;
/// It last saw it.
pub const ACKEE_SENSE_SIGHT: u32 = 2;
/// It was last hurt by it.
pub const ACKEE_SENSE_DAMAGE: u32 = 3;
/// A teammate within its team sense's radius sensed it this step and passed it on: the
/// weakest sense (ABI 1.51; before, it was reported as `ACKEE_SENSE_SIGHT`).
pub const ACKEE_SENSE_TEAM: u32 = 4;
/// It touched it, or gameplay reported a touch: between sight and damage (ABI 1.51; before, it
/// was reported as `ACKEE_SENSE_DAMAGE`).
pub const ACKEE_SENSE_TOUCH: u32 = 5;

/// [`AckeeApi::scene_added_state`]: no scene with that handle is added.
pub const ACKEE_SCENE_NONE: u32 = 0;
/// Its entities arrive at the end of the frame.
pub const ACKEE_SCENE_PENDING: u32 = 1;
/// Its entities are in the world.
pub const ACKEE_SCENE_LOADED: u32 = 2;

/// [`AckeeApi::montage_state`]: no montage with that id was played on the entity.
pub const ACKEE_MONTAGE_UNKNOWN: u32 = 0;
/// It is playing.
pub const ACKEE_MONTAGE_PLAYING: u32 = 1;
/// It played to the end of its clip.
pub const ACKEE_MONTAGE_COMPLETED: u32 = 2;
/// Another montage played into its slot cut it short.
pub const ACKEE_MONTAGE_INTERRUPTED: u32 = 3;
/// It was stopped.
pub const ACKEE_MONTAGE_STOPPED: u32 = 4;

/// [`AckeeApi::music_play`], [`AckeeApi::music_stinger`] and [`AckeeApi::music_stop`]: at once.
pub const ACKEE_QUANTIZE_NOW: u32 = 0;
/// On the next beat of the music that can be heard.
pub const ACKEE_QUANTIZE_BEAT: u32 = 1;
/// On the next bar line of the music that can be heard.
pub const ACKEE_QUANTIZE_BAR: u32 = 2;

/// [`AckeeApi::foot_features_set`]: foot locking, a planted foot pinned where it landed until
/// the animation lifts it.
pub const ACKEE_FOOT_LOCK: u32 = 1;
/// [`AckeeApi::foot_features_set`]: toe roll, the foot pivoting onto its ball where the heel is
/// higher than the ground under the toes.
pub const ACKEE_FOOT_TOE_ROLL: u32 = 2;
/// [`AckeeApi::foot_features_set`]: stride warping, the stride scaled to the speed the character
/// actually moves at over its root motion's.
pub const ACKEE_FOOT_STRIDE_WARP: u32 = 4;

/// [`AckeeApi::asset_state`]: nothing has asked for the asset, or it is not one a preload knows.
pub const ACKEE_ASSET_NONE: u32 = 0;
/// [`AckeeApi::asset_state`]: preloading on the I/O workers.
pub const ACKEE_ASSET_LOADING: u32 = 1;
/// [`AckeeApi::asset_state`]: decoded and in the asset cache; a spawn of it loads nothing.
pub const ACKEE_ASSET_READY: u32 = 2;
/// [`AckeeApi::asset_state`]: it could not be read or decoded (the log says why). A spawn of it
/// fails as it would have without the preload.
pub const ACKEE_ASSET_FAILED: u32 = 3;

/// [`AckeeSoundSpatial::rolloff`]: the inverse-distance law (how a real point source fades)
/// from the minimum distance, eased so that it reaches silence at the maximum.
pub const ACKEE_ROLLOFF_INVERSE: u32 = 0;
/// [`AckeeSoundSpatial::rolloff`]: full volume at the minimum distance, falling in a straight
/// line to silence at the maximum.
pub const ACKEE_ROLLOFF_LINEAR: u32 = 1;
/// [`AckeeSoundSpatial::rolloff`]: falling evenly in decibels, from 0 dB at the minimum
/// distance to -60 dB at the maximum, then silence (ABI 1.51, [`ACKEE_MIX_DESK_MINOR`]; an
/// older host hears it as [`ACKEE_ROLLOFF_INVERSE`]).
pub const ACKEE_ROLLOFF_LOGARITHMIC: u32 = 2;
/// [`AckeeSoundSpatial::rolloff`]: this plus a project curve's number
/// ([`AckeeApi::audio_curve_find`]) falls as that `[[audio.attenuation]]` curve draws (ABI 1.51;
/// an older host hears it as [`ACKEE_ROLLOFF_INVERSE`]).
pub const ACKEE_ROLLOFF_CURVE_BASE: u32 = 16;
/// [`AckeeSoundSpatial::flags`]: the sound loops until [`AckeeApi::sound_stop`] stops it.
pub const ACKEE_SOUND_LOOP: u32 = 1;
/// A font id for the text calls: the engine's default, Hack, with the project's fallback fonts
/// (`[ui] fonts`) after it.
pub const ACKEE_FONT_DEFAULT: u32 = 0;

/// [`AckeeApi::consent_get`]'s `kind`: crash reports, sent to the game's crash service.
pub const ACKEE_CONSENT_CRASH_REPORTS: u32 = 0;
/// [`AckeeApi::consent_get`]'s `kind`: telemetry, how the game runs on the player's machine.
pub const ACKEE_CONSENT_TELEMETRY: u32 = 1;
/// [`AckeeApi::consent_get`]'s answer: not asked yet (nothing is sent).
pub const ACKEE_CONSENT_UNSET: i32 = -1;
/// [`AckeeApi::consent_get`]'s answer: the player said no.
pub const ACKEE_CONSENT_REFUSED: i32 = 0;
/// [`AckeeApi::consent_get`]'s answer: the player agreed.
pub const ACKEE_CONSENT_GRANTED: i32 = 1;

/// [`AckeeWindowMode::mode`]: a window with a title bar and borders, that can be moved and
/// resized.
pub const ACKEE_WINDOW_WINDOWED: u32 = 0;
/// [`AckeeWindowMode::mode`]: a window with no title bar or borders, centred on its monitor.
pub const ACKEE_WINDOW_BORDERLESS: u32 = 1;
/// [`AckeeWindowMode::mode`]: a borderless window covering its monitor, at the desktop's
/// display mode.
pub const ACKEE_WINDOW_BORDERLESS_FULLSCREEN: u32 = 2;
/// [`AckeeWindowMode::mode`]: the monitor switched to a display mode of the game's, the window
/// covering it.
pub const ACKEE_WINDOW_FULLSCREEN: u32 = 3;
/// [`AckeeWindowMode::monitor`]: the monitor the window is on.
pub const ACKEE_MONITOR_CURRENT: u32 = u32::MAX;
/// [`AckeeMonitor::flags`]: the primary monitor.
pub const ACKEE_MONITOR_PRIMARY: u32 = 1;
/// [`AckeeMonitor::flags`]: the monitor the window is on.
pub const ACKEE_MONITOR_HAS_WINDOW: u32 = 2;

/// A mixer bus, for [`AckeeApi::sound_set_reverb`]: the master, which carries the other three.
pub const ACKEE_BUS_MASTER: u32 = 0;
/// A mixer bus: the ambience beds.
pub const ACKEE_BUS_AMBIENCE: u32 = 1;
/// A mixer bus: one-shots and loops, unless another bus is named.
pub const ACKEE_BUS_SFX: u32 = 2;
/// A mixer bus: the music.
pub const ACKEE_BUS_MUSIC: u32 = 3;

/// First minor version with the character calls (animation graphs, rigs, sockets, blendshapes,
/// faces and variants). A module that may be loaded by an older host checks
/// [`AckeeApi::abi_minor`] against this before calling them; the SDKs do it for you.
pub const ACKEE_CHARACTERS_MINOR: u32 = 14;

/// First minor version with the weather calls (the state, presets, the clock, the sun, the
/// weather events of the tick and looping sounds). Checked the same way
/// [`ACKEE_CHARACTERS_MINOR`] is, and by the same SDK helpers.
pub const ACKEE_WEATHER_MINOR: u32 = 15;

/// First minor version whose [`AckeeModuleDesc`] has the `ext` field.
pub const ACKEE_MODULE_EXT_MINOR: u32 = 3;

/// First minor version whose [`AckeeComponentExt`] has the `flags` field.
pub const ACKEE_COMPONENT_FLAGS_MINOR: u32 = 9;

/// [`AckeeComponentExt::flags`]: the type's `on_tick` and `on_fixed_tick` may run on several
/// threads at once, one entity per call.
///
/// The host then dispatches the type's entities in row chunks across the engine's workers.
/// Opting in is a promise about the callback: it may read and write **its own** entity and its
/// own fields, query the world, and queue engine requests (spawning, despawning, sounds,
/// events, logging); anything else returns a default and is logged once for the type. A
/// callback that touches a `static`, or another entity's component, is not safe to flag — and
/// nothing can check that for you, which is why it is opt-in per type.
pub const ACKEE_COMPONENT_PARALLEL: u32 = 1 << 0;

/// Name of the function every module exports.
pub const ACKEE_MODULE_INIT_SYMBOL: &str = "ackee_module_init";

/// Returns the ABI version as `major << 16 | minor`.
pub const fn ackee_api_packed_version() -> u32 {
    (ACKEE_API_VERSION_MAJOR << 16) | ACKEE_API_VERSION_MINOR
}

// ----- Status, languages, log levels -------------------------------------------------------

pub type AckeeStatus = i32;
pub const ACKEE_OK: AckeeStatus = 0;
pub const ACKEE_ERROR: AckeeStatus = 1;

pub const ACKEE_LANGUAGE_CPP: u32 = 1;
pub const ACKEE_LANGUAGE_RUST: u32 = 2;
/// Graph modules (visual scripts). The host loads them itself; no module reports this id.
pub const ACKEE_LANGUAGE_GRAPH: u32 = 3;

pub const ACKEE_LOG_TRACE: u32 = 0;
pub const ACKEE_LOG_DEBUG: u32 = 1;
pub const ACKEE_LOG_INFO: u32 = 2;
pub const ACKEE_LOG_WARN: u32 = 3;
pub const ACKEE_LOG_ERROR: u32 = 4;

/// Property types for [`AckeeFieldInfo::type_`]. Values match `ackee_reflect::PropertyType`.
pub const ACKEE_PROPERTY_BOOL: u32 = 1;
pub const ACKEE_PROPERTY_I32: u32 = 2;
pub const ACKEE_PROPERTY_I64: u32 = 3;
pub const ACKEE_PROPERTY_U32: u32 = 4;
pub const ACKEE_PROPERTY_U64: u32 = 5;
pub const ACKEE_PROPERTY_F32: u32 = 6;
pub const ACKEE_PROPERTY_F64: u32 = 7;
pub const ACKEE_PROPERTY_VEC3: u32 = 8;
pub const ACKEE_PROPERTY_QUAT: u32 = 9;
// ABI 1.4
/// [`AckeeString`] with UTF-8 text.
pub const ACKEE_PROPERTY_STRING: u32 = 10;
/// [`AckeeEntity`].
pub const ACKEE_PROPERTY_ENTITY: u32 = 11;
/// `int32_t` holding a value of the enum named by [`AckeeFieldExt::type_name`].
pub const ACKEE_PROPERTY_ENUM: u32 = 12;
/// Two `f32`s.
pub const ACKEE_PROPERTY_VEC2: u32 = 13;
/// Four `f32`s.
pub const ACKEE_PROPERTY_VEC4: u32 = 14;
/// [`AckeeColor`]: linear RGBA.
pub const ACKEE_PROPERTY_COLOR: u32 = 15;
/// Sixteen `f32`s, column-major.
pub const ACKEE_PROPERTY_MAT4: u32 = 16;
/// [`AckeeString`] with a path relative to the asset directory.
pub const ACKEE_PROPERTY_ASSET: u32 = 17;
/// [`AckeeArray`] of [`AckeeFieldExt::element_type`] elements.
pub const ACKEE_PROPERTY_ARRAY: u32 = 18;
/// The struct named by [`AckeeFieldExt::type_name`], stored in place.
pub const ACKEE_PROPERTY_STRUCT: u32 = 19;
/// [`AckeeFieldExt::array_length`] elements of [`AckeeFieldExt::element_type`], in place.
pub const ACKEE_PROPERTY_FIXED_ARRAY: u32 = 20;

/// Flags for [`AckeeFieldExt::flags`]. Values match `ackee_reflect::FieldFlags`.
pub const ACKEE_FIELD_REPLICATED: u32 = 1 << 0;
pub const ACKEE_FIELD_REP_NOTIFY: u32 = 1 << 1;
pub const ACKEE_FIELD_SAVE_GAME: u32 = 1 << 2;
pub const ACKEE_FIELD_TRANSIENT: u32 = 1 << 3;
pub const ACKEE_FIELD_EDIT_READ_ONLY: u32 = 1 << 4;
pub const ACKEE_FIELD_HIDDEN: u32 = 1 << 5;
/// Replicated to every client but the entity's owner, who gets it only when it first learns of
/// the entity (ABI 1.51, Phase 88c): what the owner predicts for itself.
pub const ACKEE_FIELD_REP_SKIP_OWNER: u32 = 1 << 6;
/// Replicated to the entity's owner alone; other clients hold the type's zero (ABI 1.51).
pub const ACKEE_FIELD_REP_OWNER_ONLY: u32 = 1 << 7;
/// Replicated only when a client first learns of the entity (ABI 1.51).
pub const ACKEE_FIELD_REP_INITIAL_ONLY: u32 = 1 << 8;
/// `range_min` and `range_max` are set.
pub const ACKEE_FIELD_HAS_RANGE: u32 = 1 << 16;
/// `step` is set.
pub const ACKEE_FIELD_HAS_STEP: u32 = 1 << 17;

/// Flags for [`AckeeFunctionInfo::flags`]. Values match `ackee_reflect::FunctionFlags`.
pub const ACKEE_FUNCTION_PURE: u32 = 1 << 0;
pub const ACKEE_FUNCTION_GRAPH_CALLABLE: u32 = 1 << 1;
pub const ACKEE_FUNCTION_RPC_SERVER: u32 = 1 << 2;
pub const ACKEE_FUNCTION_RPC_CLIENT: u32 = 1 << 3;
pub const ACKEE_FUNCTION_RPC_MULTICAST: u32 = 1 << 4;
pub const ACKEE_FUNCTION_RELIABLE: u32 = 1 << 5;

// ----- Keys --------------------------------------------------------------------------------

pub const ACKEE_KEY_UNKNOWN: u32 = 0;
pub const ACKEE_KEY_A: u32 = 1;
pub const ACKEE_KEY_B: u32 = 2;
pub const ACKEE_KEY_C: u32 = 3;
pub const ACKEE_KEY_D: u32 = 4;
pub const ACKEE_KEY_E: u32 = 5;
pub const ACKEE_KEY_F: u32 = 6;
pub const ACKEE_KEY_G: u32 = 7;
pub const ACKEE_KEY_H: u32 = 8;
pub const ACKEE_KEY_I: u32 = 9;
pub const ACKEE_KEY_J: u32 = 10;
pub const ACKEE_KEY_K: u32 = 11;
pub const ACKEE_KEY_L: u32 = 12;
pub const ACKEE_KEY_M: u32 = 13;
pub const ACKEE_KEY_N: u32 = 14;
pub const ACKEE_KEY_O: u32 = 15;
pub const ACKEE_KEY_P: u32 = 16;
pub const ACKEE_KEY_Q: u32 = 17;
pub const ACKEE_KEY_R: u32 = 18;
pub const ACKEE_KEY_S: u32 = 19;
pub const ACKEE_KEY_T: u32 = 20;
pub const ACKEE_KEY_U: u32 = 21;
pub const ACKEE_KEY_V: u32 = 22;
pub const ACKEE_KEY_W: u32 = 23;
pub const ACKEE_KEY_X: u32 = 24;
pub const ACKEE_KEY_Y: u32 = 25;
pub const ACKEE_KEY_Z: u32 = 26;
pub const ACKEE_KEY_DIGIT_0: u32 = 27;
pub const ACKEE_KEY_DIGIT_1: u32 = 28;
pub const ACKEE_KEY_DIGIT_2: u32 = 29;
pub const ACKEE_KEY_DIGIT_3: u32 = 30;
pub const ACKEE_KEY_DIGIT_4: u32 = 31;
pub const ACKEE_KEY_DIGIT_5: u32 = 32;
pub const ACKEE_KEY_DIGIT_6: u32 = 33;
pub const ACKEE_KEY_DIGIT_7: u32 = 34;
pub const ACKEE_KEY_DIGIT_8: u32 = 35;
pub const ACKEE_KEY_DIGIT_9: u32 = 36;
pub const ACKEE_KEY_SPACE: u32 = 37;
pub const ACKEE_KEY_ENTER: u32 = 38;
pub const ACKEE_KEY_ESCAPE: u32 = 39;
pub const ACKEE_KEY_TAB: u32 = 40;
pub const ACKEE_KEY_BACKSPACE: u32 = 41;
pub const ACKEE_KEY_LEFT: u32 = 42;
pub const ACKEE_KEY_RIGHT: u32 = 43;
pub const ACKEE_KEY_UP: u32 = 44;
pub const ACKEE_KEY_DOWN: u32 = 45;
pub const ACKEE_KEY_SHIFT_LEFT: u32 = 46;
pub const ACKEE_KEY_SHIFT_RIGHT: u32 = 47;
pub const ACKEE_KEY_CONTROL_LEFT: u32 = 48;
pub const ACKEE_KEY_CONTROL_RIGHT: u32 = 49;
pub const ACKEE_KEY_ALT_LEFT: u32 = 50;
pub const ACKEE_KEY_ALT_RIGHT: u32 = 51;
/// The key left of 1 (` and ~ on a US layout): where games put a developer console.
pub const ACKEE_KEY_BACKQUOTE: u32 = 52;
pub const ACKEE_KEY_MINUS: u32 = 53;
pub const ACKEE_KEY_EQUAL: u32 = 54;
pub const ACKEE_KEY_PERIOD: u32 = 55;
pub const ACKEE_KEY_F1: u32 = 56;
/// Home, End and Delete (ABI 1.51, [`ACKEE_TEXT_EXTRAS_MINOR`]); an older host answers them as
/// a key there is not.
pub const ACKEE_KEY_HOME: u32 = 57;
pub const ACKEE_KEY_END: u32 = 58;
pub const ACKEE_KEY_DELETE: u32 = 59;

pub const ACKEE_MOUSE_LEFT: u32 = 1;
pub const ACKEE_MOUSE_RIGHT: u32 = 2;
pub const ACKEE_MOUSE_MIDDLE: u32 = 3;

// ----- Gamepads (ABI 1.17) -----------------------------------------------------------------
//
// Every pad is read through one layout, named by where a button is rather than what it says:
// south is A on an Xbox pad, cross on a PlayStation one and B on a Nintendo one. Pads are
// numbered for the calls that take one: 0 is the player's pad (the one used last), 1 to 8
// the pads by the slot they connected in, each keeping its number while it stays.

/// The player's pad: whichever was used last.
pub const ACKEE_PAD_PLAYER: u32 = 0;
/// The most pads there are numbers for (1 to 8).
pub const ACKEE_PAD_MAX: u32 = 8;

/// The bottom face button: A on Xbox, cross on PlayStation, B on Nintendo.
pub const ACKEE_PAD_BUTTON_SOUTH: u32 = 0;
/// The right face button: B on Xbox, circle on PlayStation, A on Nintendo.
pub const ACKEE_PAD_BUTTON_EAST: u32 = 1;
/// The left face button: X on Xbox, square on PlayStation, Y on Nintendo.
pub const ACKEE_PAD_BUTTON_WEST: u32 = 2;
/// The top face button: Y on Xbox, triangle on PlayStation, X on Nintendo.
pub const ACKEE_PAD_BUTTON_NORTH: u32 = 3;
pub const ACKEE_PAD_BUTTON_LEFT_BUMPER: u32 = 4;
pub const ACKEE_PAD_BUTTON_RIGHT_BUMPER: u32 = 5;
/// The left trigger pulled past the trigger threshold (see [`AckeeApi::pad_set_deadzones`]).
pub const ACKEE_PAD_BUTTON_LEFT_TRIGGER: u32 = 6;
pub const ACKEE_PAD_BUTTON_RIGHT_TRIGGER: u32 = 7;
/// View or Back, Share or Create, minus.
pub const ACKEE_PAD_BUTTON_SELECT: u32 = 8;
/// Menu or Start, Options, plus.
pub const ACKEE_PAD_BUTTON_START: u32 = 9;
/// Clicking the left stick.
pub const ACKEE_PAD_BUTTON_LEFT_STICK: u32 = 10;
pub const ACKEE_PAD_BUTTON_RIGHT_STICK: u32 = 11;
pub const ACKEE_PAD_BUTTON_DPAD_UP: u32 = 12;
pub const ACKEE_PAD_BUTTON_DPAD_DOWN: u32 = 13;
pub const ACKEE_PAD_BUTTON_DPAD_LEFT: u32 = 14;
pub const ACKEE_PAD_BUTTON_DPAD_RIGHT: u32 = 15;

/// Stick axes run from -1 to 1 with up and right positive; triggers from 0 to 1.
pub const ACKEE_PAD_AXIS_LEFT_X: u32 = 0;
pub const ACKEE_PAD_AXIS_LEFT_Y: u32 = 1;
pub const ACKEE_PAD_AXIS_RIGHT_X: u32 = 2;
pub const ACKEE_PAD_AXIS_RIGHT_Y: u32 = 3;
pub const ACKEE_PAD_AXIS_LEFT_TRIGGER: u32 = 4;
pub const ACKEE_PAD_AXIS_RIGHT_TRIGGER: u32 = 5;

pub const ACKEE_PAD_STICK_LEFT: u32 = 0;
pub const ACKEE_PAD_STICK_RIGHT: u32 = 1;

/// [`AckeeApi::pad_family`]: no pad.
pub const ACKEE_PAD_FAMILY_NONE: u32 = 0;
/// A pad nobody recognised; Xbox-style prompts suit most.
pub const ACKEE_PAD_FAMILY_GENERIC: u32 = 1;
/// An Xbox pad, anything XInput, and every pad Steam Input hands a game.
pub const ACKEE_PAD_FAMILY_XBOX: u32 = 2;
pub const ACKEE_PAD_FAMILY_PLAYSTATION: u32 = 3;
pub const ACKEE_PAD_FAMILY_NINTENDO: u32 = 4;
/// A Steam Controller, or the Steam Deck's own controls, through Steam Input (ABI 1.41). A
/// module built against an older ABI reads it as a family it does not know.
pub const ACKEE_PAD_FAMILY_STEAM: u32 = 5;

/// [`AckeeApi::last_input_device`]: the keyboard or the mouse.
pub const ACKEE_INPUT_DEVICE_KEYBOARD_MOUSE: u32 = 0;
/// [`AckeeApi::last_input_device`]: a gamepad.
pub const ACKEE_INPUT_DEVICE_GAMEPAD: u32 = 1;

pub const ACKEE_ALIGN_LEFT: u32 = 0;
pub const ACKEE_ALIGN_CENTER: u32 = 1;
pub const ACKEE_ALIGN_RIGHT: u32 = 2;

// ----- Physics (ABI 1.5) -------------------------------------------------------------------

/// Shapes for [`AckeeApi::shape_cast`] ([`AckeeShape::type_`]).
pub const ACKEE_SHAPE_BALL: u32 = 1;
pub const ACKEE_SHAPE_CUBOID: u32 = 2;
/// Along Y.
pub const ACKEE_SHAPE_CAPSULE: u32 = 3;
/// Along Y.
pub const ACKEE_SHAPE_CYLINDER: u32 = 4;
/// Along Y, base at `-half_height`.
pub const ACKEE_SHAPE_CONE: u32 = 5;
/// A cuboid with `radius` added around its edges.
pub const ACKEE_SHAPE_ROUND_CUBOID: u32 = 6;

/// Axes of a joint's frame, for [`AckeeApi::joint_get_position`] and
/// [`AckeeApi::joint_set_motor_target`]. X is along the joint's `axis`.
pub const ACKEE_JOINT_AXIS_LINEAR_X: u32 = 0;
pub const ACKEE_JOINT_AXIS_LINEAR_Y: u32 = 1;
pub const ACKEE_JOINT_AXIS_LINEAR_Z: u32 = 2;
pub const ACKEE_JOINT_AXIS_ANGULAR_X: u32 = 3;
pub const ACKEE_JOINT_AXIS_ANGULAR_Y: u32 = 4;
pub const ACKEE_JOINT_AXIS_ANGULAR_Z: u32 = 5;

/// A layer mask naming every collision layer. Bit `i` of a mask is the project's layer `i`;
/// [`AckeeApi::physics_layer_mask`] gives a named layer's bit.
pub const ACKEE_LAYERS_ALL: u32 = 0xFFFF_FFFF;

// ----- Networking (ABI 1.7) ---------------------------------------------------------------

/// [`AckeeApi::net_mode`]: no networking.
pub const ACKEE_NET_STANDALONE: u32 = 0;
/// A server without a local player.
pub const ACKEE_NET_DEDICATED_SERVER: u32 = 1;
/// A server with a local player.
pub const ACKEE_NET_LISTEN_SERVER: u32 = 2;
/// Connected to a server.
pub const ACKEE_NET_CLIENT: u32 = 3;
/// The owner id of the server (and of entities no client owns).
pub const ACKEE_NET_SERVER: u32 = 0;
/// [`AckeeApi::net_owner`] of an entity that is not replicated.
pub const ACKEE_NET_NO_OWNER: u32 = 0xFFFF_FFFF;

// ----- Ragdolls (ABI 1.6) ------------------------------------------------------------------

/// Ragdoll modes for [`AckeeApi::ragdoll_set_mode`] and [`AckeeRagdollState::mode`].
/// The bodies follow the animation.
pub const ACKEE_RAGDOLL_KINEMATIC: u32 = 0;
/// The bodies fall freely and the animation follows them.
pub const ACKEE_RAGDOLL_DYNAMIC: u32 = 1;
/// Motors track the animation.
pub const ACKEE_RAGDOLL_POWERED: u32 = 2;
/// Powered (or loose with strength 0) from a named bone down, kinematic above.
pub const ACKEE_RAGDOLL_PARTIAL: u32 = 3;

// ----- Plain data --------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct AckeeEntity {
    pub index: u32,
    pub generation: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeVec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// How the window covers the screen (ABI 1.20): what [`AckeeApi::window_mode_get`] reads and
/// [`AckeeApi::window_mode_set`] asks for.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AckeeWindowMode {
    /// One of the `ACKEE_WINDOW_*` constants.
    pub mode: u32,
    /// A monitor's place in the list ([`AckeeApi::monitor_get`]), or [`ACKEE_MONITOR_CURRENT`].
    pub monitor: u32,
    /// In physical pixels. Read: the window's inside. Asked for: the window's size in the two
    /// windowed modes, and the display mode's in exclusive fullscreen; zero keeps the window's
    /// size, or takes the desktop's display mode. Borderless fullscreen takes its monitor's.
    pub width: u32,
    pub height: u32,
    /// Refreshes a second, times a thousand. Read: the display mode in force on the window's
    /// monitor (0 where not known). Asked for, exclusive fullscreen only: zero is the desktop's
    /// where the size is the desktop's, and otherwise the fastest the size has.
    pub refresh_millihertz: u32,
}

/// A monitor (ABI 1.20), as [`AckeeApi::monitor_get`] reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeMonitor {
    /// Its top-left corner on the desktop, in physical pixels.
    pub x: i32,
    pub y: i32,
    /// Its size in physical pixels: the desktop's display mode.
    pub width: u32,
    pub height: u32,
    /// The desktop's refresh, in millihertz; 0 where the platform does not say.
    pub refresh_millihertz: u32,
    /// Physical pixels to a logical one.
    pub scale_factor: f32,
    /// [`ACKEE_MONITOR_PRIMARY`] and [`ACKEE_MONITOR_HAS_WINDOW`].
    pub flags: u32,
}

/// One of a monitor's display modes (ABI 1.20), as [`AckeeApi::display_mode_get`] reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AckeeDisplayMode {
    pub width: u32,
    pub height: u32,
    /// Refreshes a second, times a thousand: 59,940 is 59.94 Hz.
    pub refresh_millihertz: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeVec2 {
    pub x: f32,
    pub y: f32,
}

/// Linear RGBA.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// A rectangle in UI units: top-left corner and size.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// How a positional sound is heard (ABI 1.22, [`AckeeApi::sound_play_at`]): from the active
/// camera, panned between the speakers by which side of it the sound is on and quieter with
/// distance.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeSoundSpatial {
    /// Metres within which the sound is at its full volume; at least a centimetre.
    pub min_distance: f32,
    /// Metres beyond which it is silent; at least the minimum distance.
    pub max_distance: f32,
    /// How the volume falls between the two: [`ACKEE_ROLLOFF_INVERSE`],
    /// [`ACKEE_ROLLOFF_LINEAR`], or (ABI 1.51) [`ACKEE_ROLLOFF_LOGARITHMIC`] or
    /// [`ACKEE_ROLLOFF_CURVE_BASE`] plus a project curve's number.
    pub rolloff: u32,
    /// The mixer bus it plays on (`ACKEE_BUS_*`), whose volume and reverb it takes:
    /// [`ACKEE_BUS_SFX`] for most sounds, [`ACKEE_BUS_AMBIENCE`] for a bed with a place.
    pub bus: u32,
    /// [`ACKEE_SOUND_LOOP`], or zero for a one-shot.
    pub flags: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeQuat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

/// No rotation.
impl Default for AckeeQuat {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeTransform {
    pub translation: AckeeVec3,
    pub rotation: AckeeQuat,
    pub scale: AckeeVec3,
}

/// One reflected property of a component type.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeFieldInfo {
    /// NUL-terminated UTF-8 name.
    pub name: *const c_char,
    /// One of the `ACKEE_PROPERTY_*` constants.
    pub type_: u32,
    /// Byte offset from the start of the object.
    pub offset: u32,
}

/// A string property. The text lives in a buffer from [`AckeeApi::string_assign`]; all
/// zeros is the empty string. Read it directly, but change it only through the API.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeString {
    /// UTF-8 bytes (not NUL-terminated), or null when empty.
    pub data: *mut c_char,
    pub length: u32,
    pub capacity: u32,
}

/// A dynamic array property. Elements live in a buffer from [`AckeeApi::array_resize`];
/// all zeros is the empty array.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeArray {
    pub data: *mut c_void,
    pub length: u32,
    pub capacity: u32,
}

/// A borrowed UTF-8 string (not NUL-terminated).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeStr {
    pub data: *const c_char,
    pub length: usize,
}

/// The payload of an [`AckeeValue`]; `type_` says which member is set.
#[repr(C)]
#[derive(Clone, Copy)]
pub union AckeeValueData {
    pub boolean: bool,
    pub i32_: i32,
    pub i64_: i64,
    pub u32_: u32,
    pub u64_: u64,
    pub f32_: f32,
    pub f64_: f64,
    pub vec2: AckeeVec2,
    pub vec3: AckeeVec3,
    /// Vec4, Quat and Color.
    pub vec4: [f32; 4],
    pub entity: AckeeEntity,
    /// String and Asset; valid only for the duration of the call.
    pub string: AckeeStr,
}

impl std::fmt::Debug for AckeeValueData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AckeeValueData { .. }")
    }
}

/// A function argument, return value or event argument.
///
/// Arrays, structs, fixed arrays and matrices can't be passed as values yet.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeValue {
    /// One of the `ACKEE_PROPERTY_*` constants.
    pub type_: u32,
    pub _reserved: u32,
    pub data: AckeeValueData,
}

/// Property metadata added in 1.4, parallel to [`AckeeComponentInfo::fields`] (or a
/// struct's fields). Append-only; read up to the table's entry size.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeFieldExt {
    /// `ACKEE_FIELD_*` flags.
    pub flags: u32,
    /// Element type of an `ARRAY` or `FIXED_ARRAY` property, else 0.
    pub element_type: u32,
    /// The enum or struct named by an `ENUM` or `STRUCT` property or element, else null.
    pub type_name: *const c_char,
    /// Element count of a `FIXED_ARRAY`.
    pub array_length: u32,
    /// Bits per component when replicated (0: full precision).
    pub quantize_bits: u32,
    pub quantize_min: f64,
    pub quantize_max: f64,
    pub range_min: f64,
    pub range_max: f64,
    pub step: f64,
    /// NUL-terminated inspector tooltip, or null.
    pub tooltip: *const c_char,
    /// NUL-terminated inspector group, or null.
    pub category: *const c_char,
    /// NUL-terminated name of the component function called for `REP_NOTIFY`, or null.
    pub notify: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEnumValue {
    pub name: *const c_char,
    pub value: i32,
    pub _reserved: u32,
}

/// An enum used by properties, elements or parameters.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEnumInfo {
    /// NUL-terminated name, unique within the module.
    pub name: *const c_char,
    pub values: *const AckeeEnumValue,
    pub value_count: u32,
    pub _reserved: u32,
}

/// A struct used by properties or elements.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeStructInfo {
    /// NUL-terminated name, unique within the module.
    pub name: *const c_char,
    pub size: u64,
    pub align: u64,
    pub fields: *const AckeeFieldInfo,
    pub field_count: u32,
    /// `sizeof(AckeeFieldExt)` as built by the module.
    pub field_ext_size: u32,
    /// One entry per field, or null.
    pub field_ext: *const AckeeFieldExt,
}

/// A parameter of a function or event.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeParamInfo {
    pub name: *const c_char,
    /// One of the `ACKEE_PROPERTY_*` constants that [`AckeeValue`] can carry.
    pub type_: u32,
    pub _reserved: u32,
    /// The enum named by an `ENUM` parameter, else null.
    pub type_name: *const c_char,
}

/// A component function callable by name ([`AckeeApi::call_function`], the engine, graphs
/// and RPCs).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeFunctionInfo {
    pub name: *const c_char,
    /// `ACKEE_FUNCTION_*` flags.
    pub flags: u32,
    pub param_count: u32,
    pub params: *const AckeeParamInfo,
    /// Return type (`ACKEE_PROPERTY_*`, not `STRING` or `ASSET`), or 0 for none.
    pub return_type: u32,
    pub _reserved: u32,
    /// The enum named by an `ENUM` return type, else null.
    pub return_type_name: *const c_char,
    /// Calls the function on a live object. `args` has `arg_count` values already checked
    /// against the parameters; the function writes its result (if any) to `out`.
    pub invoke: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            args: *const AckeeValue,
            arg_count: u32,
            out: *mut AckeeValue,
        ) -> AckeeStatus,
    >,
}

/// An event a component can emit with [`AckeeApi::event_emit`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEventInfo {
    pub name: *const c_char,
    pub param_count: u32,
    pub _reserved: u32,
    pub params: *const AckeeParamInfo,
}

/// Per-call context handed to component callbacks.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeContext {
    pub api: *const AckeeApi,
    /// Opaque host state; pass it back to every [`AckeeApi`] function.
    pub host: *mut c_void,
    /// The entity that owns the component being called.
    pub entity: AckeeEntity,
}

/// Initializes a host-allocated object in place.
pub type AckeeConstructFn = unsafe extern "C" fn(object: *mut c_void) -> AckeeStatus;
/// Destroys an object in place; the host frees the memory afterwards.
pub type AckeeDestructFn = unsafe extern "C" fn(object: *mut c_void);
pub type AckeeCallbackFn =
    unsafe extern "C" fn(object: *mut c_void, context: *const AckeeContext) -> AckeeStatus;
pub type AckeeTickFn = unsafe extern "C" fn(
    object: *mut c_void,
    context: *const AckeeContext,
    delta_seconds: f32,
) -> AckeeStatus;
/// The type of [`AckeeComponentExt::on_client_connected`] and `on_client_disconnected`
/// (ABI 1.7): `client` is the client's id.
pub type AckeeClientFn = unsafe extern "C" fn(
    object: *mut c_void,
    context: *const AckeeContext,
    client: u32,
) -> AckeeStatus;
/// The type of [`AckeeComponentExt::on_rep_notify`]: `field` is the property's name.
pub type AckeeRepNotifyFn = unsafe extern "C" fn(
    object: *mut c_void,
    context: *const AckeeContext,
    field: AckeeStr,
) -> AckeeStatus;
/// Calls a component function; see [`AckeeFunctionInfo::invoke`].
pub type AckeeInvokeFn = unsafe extern "C" fn(
    object: *mut c_void,
    context: *const AckeeContext,
    args: *const AckeeValue,
    arg_count: u32,
    out: *mut AckeeValue,
) -> AckeeStatus;

/// A component type exported by a module.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeComponentInfo {
    /// NUL-terminated UTF-8 type name, unique within the module (e.g. `"Spinner"`).
    pub name: *const c_char,
    pub size: u64,
    pub align: u64,
    pub fields: *const AckeeFieldInfo,
    pub field_count: u32,
    // Function types are spelled out (not the aliases above) so cbindgen emits
    // nullable function pointers. Signatures must match the aliases.
    /// Required. See [`AckeeConstructFn`].
    pub construct: Option<unsafe extern "C" fn(object: *mut c_void) -> AckeeStatus>,
    /// Required. See [`AckeeDestructFn`].
    pub destruct: Option<unsafe extern "C" fn(object: *mut c_void)>,
    pub on_begin_play: Option<
        unsafe extern "C" fn(object: *mut c_void, context: *const AckeeContext) -> AckeeStatus,
    >,
    pub on_tick: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            delta_seconds: f32,
        ) -> AckeeStatus,
    >,
    pub on_end_play: Option<
        unsafe extern "C" fn(object: *mut c_void, context: *const AckeeContext) -> AckeeStatus,
    >,
}

/// What `ackee_module_init` returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeModuleDesc {
    pub abi_major: u32,
    pub abi_minor: u32,
    /// NUL-terminated module name; component types are addressed as `module.Type`.
    pub name: *const c_char,
    /// `ACKEE_LANGUAGE_CPP` or `ACKEE_LANGUAGE_RUST`.
    pub language: u32,
    /// C++: the `__cplusplus` value (e.g. 202002). Rust: the edition (e.g. 2024).
    pub language_version: u32,
    /// NUL-terminated compiler description, e.g. `"rustc 1.98.1"` or `"MSVC 19.44"`.
    pub toolchain: *const c_char,
    pub components: *const AckeeComponentInfo,
    pub component_count: u32,

    // ----- ABI 1.3 --------------------------------------------------------------------------
    /// Extension data, or null. Only present (and read) when `abi_minor >= 3`.
    pub ext: *const AckeeModuleExt,
}

/// Module data added after 1.2. Append-only: the host reads only the fields that fit in
/// `struct_size`, and each table entry only up to the table's entry size.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeModuleExt {
    /// `sizeof(AckeeModuleExt)` as built by the module.
    pub struct_size: u32,
    /// `sizeof(AckeeComponentExt)` as built by the module.
    pub component_ext_size: u32,
    /// One entry per component, in the order of [`AckeeModuleDesc::components`], each
    /// `component_ext_size` bytes; or null.
    pub component_ext: *const AckeeComponentExt,

    // ----- ABI 1.4 --------------------------------------------------------------------------
    pub enum_count: u32,
    /// `sizeof(AckeeEnumInfo)` as built by the module.
    pub enum_info_size: u32,
    /// Enums used by properties, elements and parameters, or null.
    pub enums: *const AckeeEnumInfo,
    pub struct_count: u32,
    /// `sizeof(AckeeStructInfo)` as built by the module.
    pub struct_info_size: u32,
    /// Structs used by properties and elements, or null.
    pub structs: *const AckeeStructInfo,

    // ----- ABI 1.30 -------------------------------------------------------------------------
    pub test_count: u32,
    /// `sizeof(AckeeTestInfo)` as built by the module.
    pub test_info_size: u32,
    /// The module's tests, or null.
    pub tests: *const AckeeTestInfo,

    // ----- ABI 1.52 -------------------------------------------------------------------------
    // Read only when the module's `abi_minor` is at least [`ACKEE_DATA_SYSTEMS_MINOR`] and
    // `struct_size` reaches past `resources`.
    pub data_count: u32,
    /// `sizeof(AckeeDataInfo)` as built by the module.
    pub data_info_size: u32,
    /// The module's data components: plain data stored in the ECS's columns, or null.
    pub data: *const AckeeDataInfo,
    pub system_count: u32,
    /// `sizeof(AckeeSystemInfo)` as built by the module.
    pub system_info_size: u32,
    /// The module's systems, or null.
    pub systems: *const AckeeSystemInfo,
    pub resource_count: u32,
    /// `sizeof(AckeeDataInfo)` as built by the module, for the resources.
    pub resource_info_size: u32,
    /// The module's resources: plain-data singletons under the data components' rules, or
    /// null.
    pub resources: *const AckeeDataInfo,

    // ----- ABI 1.59 -------------------------------------------------------------------------
    // Read only when the module's `abi_minor` is at least [`ACKEE_RULE_FUNCTIONS_MINOR`] and
    // `struct_size` reaches past `functions`.
    pub function_count: u32,
    /// `sizeof(AckeeFunctionInfo)` as built by the module.
    pub function_size: u32,
    /// The module's own functions, which belong to no component, or null. A rule in a scene's
    /// rules file calls one as `module.name` (ADR 0159). `invoke` gets a null object, and a
    /// context whose entity is the one the rule is for, zeroed when it is for none; it may make
    /// every engine call, and [`AckeeApi::system_event`] gives the event that fired the rule.
    /// `flags` and the return type are not used.
    pub functions: *const AckeeFunctionInfo,
}

/// Component callbacks and data added after 1.2.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeComponentExt {
    /// Called once per fixed simulation step (before physics) with the fixed step length,
    /// for objects that have begun play (`on_begin_play` comes with the first frame
    /// update, so an object added during a frame gets fixed ticks from the next frame).
    pub on_fixed_tick: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            step_seconds: f32,
        ) -> AckeeStatus,
    >,

    // ----- ABI 1.4 --------------------------------------------------------------------------
    /// `sizeof(AckeeFieldExt)` as built by the module.
    pub field_ext_size: u32,
    pub function_count: u32,
    /// One entry per [`AckeeComponentInfo::fields`] entry, or null.
    pub field_ext: *const AckeeFieldExt,
    /// `sizeof(AckeeFunctionInfo)` as built by the module.
    pub function_size: u32,
    pub event_count: u32,
    pub functions: *const AckeeFunctionInfo,
    /// `sizeof(AckeeEventInfo)` as built by the module.
    pub event_size: u32,
    pub _reserved: u32,
    pub events: *const AckeeEventInfo,

    // ----- ABI 1.7 --------------------------------------------------------------------------
    /// On a client, after snapshot or spawn data changed a property flagged `notify`
    /// (after the property's named notify function, if it has one).
    pub on_rep_notify: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            field: AckeeStr,
        ) -> AckeeStatus,
    >,
    /// On a server, for objects that have begun play, when a client has joined.
    pub on_client_connected: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            client: u32,
        ) -> AckeeStatus,
    >,
    /// On a server, for objects that have begun play, when a client has left.
    pub on_client_disconnected: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            client: u32,
        ) -> AckeeStatus,
    >,

    // ----- ABI 1.9 --------------------------------------------------------------------------
    /// Zero or more of [`ACKEE_COMPONENT_PARALLEL`]. Read only when the module's `abi_minor`
    /// is at least [`ACKEE_COMPONENT_FLAGS_MINOR`], so older modules keep their behaviour
    /// without knowing this field exists.
    pub flags: u32,

    // ----- ABI 1.49 -------------------------------------------------------------------------
    /// How many components this component requires ([`AckeeComponentExt::requirements`]).
    /// Read only when the module's `abi_minor` is at least [`ACKEE_REQUIREMENTS_MINOR`] and
    /// `component_ext_size` reaches past `requirements`.
    pub requirement_count: u32,
    /// `sizeof(AckeeRequirementInfo)` as built by the module.
    pub requirement_size: u32,
    /// The components this one requires, in the order they are added, or null. The host
    /// resolves the names once every module of a load has registered its components (a name
    /// none has yet waits for a later load), and the requirements end when the module is
    /// unloaded; a hot reload reads them again.
    pub requirements: *const AckeeRequirementInfo,
}

/// Engine functions available to modules. Append-only; see the crate docs.
///
/// Every function takes the `host` pointer from [`AckeeContext`]. Only `log` may be
/// called with a null `host` (outside of callbacks).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeApi {
    pub abi_major: u32,
    pub abi_minor: u32,
    /// `sizeof(AckeeApi)` as built by the host.
    pub struct_size: u32,
    /// Writes a UTF-8 message (not necessarily NUL-terminated) to the engine log.
    pub log:
        unsafe extern "C" fn(host: *mut c_void, level: u32, message: *const c_char, length: usize),
    /// Seconds since the game started.
    pub time_elapsed: unsafe extern "C" fn(host: *mut c_void) -> f64,
    pub entity_is_alive: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Spawns an empty entity immediately.
    pub spawn: unsafe extern "C" fn(host: *mut c_void) -> AckeeEntity,
    /// Despawns an entity (and its children) at the end of the current script update.
    pub despawn: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> AckeeStatus,
    /// The entity's transform in world space (composed through its parents).
    pub get_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeTransform,
    ) -> AckeeStatus,
    /// Places the entity at a world-space transform (adding a transform if missing); for a
    /// child, its local transform is set to whatever achieves that.
    pub set_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeTransform,
    ) -> AckeeStatus,
    /// Is the key (an `ACKEE_KEY_*` constant) held?
    pub key_down: unsafe extern "C" fn(host: *mut c_void, key: u32) -> bool,
    /// Was the key pressed this frame?
    pub key_pressed: unsafe extern "C" fn(host: *mut c_void, key: u32) -> bool,

    // ----- ABI 1.1 --------------------------------------------------------------------------
    // Names and paths are UTF-8, passed as pointer + length (not NUL-terminated).
    /// First entity with this name, or an entity with generation 0 if none.
    pub find_entity:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> AckeeEntity,
    /// Writes up to `capacity` bytes of the entity's name to `out`; returns the full length
    /// (0 if the entity has no name).
    pub entity_name: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// A named number shared by all gameplay code and saved with the game (0 if unset).
    pub global_get:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> f64,
    pub global_set:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize, value: f64),
    /// Is any binding of the named input action held?
    pub action_down:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> bool,
    /// Was any binding of the named input action pressed this frame?
    pub action_pressed:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> bool,
    /// Value of a named input axis in [-1, 1].
    pub axis_value:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> f32,
    pub velocity_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeVec3,
    ) -> AckeeStatus,
    pub velocity_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeVec3,
    ) -> AckeeStatus,
    pub apply_impulse: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        impulse: *const AckeeVec3,
    ) -> AckeeStatus,
    /// Moves a character-controller entity by `desired` (world units), sliding along
    /// obstacles, climbing steps and pushing dynamic bodies.
    pub move_character: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        desired: *const AckeeVec3,
        delta_seconds: f32,
        out: *mut AckeeCharacterMove,
    ) -> AckeeStatus,
    /// Closest solid hit along a ray (sensors ignored); `exclude` may be a zero entity.
    pub raycast: unsafe extern "C" fn(
        host: *mut c_void,
        origin: *const AckeeVec3,
        direction: *const AckeeVec3,
        max_distance: f32,
        exclude: AckeeEntity,
        out: *mut AckeeRayHit,
    ) -> bool,
    /// Entities overlapping the entity's sensor collider. Writes up to `capacity` entities and
    /// returns the total count.
    pub overlaps: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// Plays a sound file, relative to the game's asset directory. `volume` is linear.
    pub play_sound: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        volume: f32,
    ) -> AckeeStatus,
    /// Short status line shown by the player (window title); replaces the previous one.
    pub set_status_text:
        unsafe extern "C" fn(host: *mut c_void, text: *const c_char, length: usize),
    /// Spawns a prefab (relative to the asset directory) at `transform`. The returned entity
    /// exists immediately; its components are added at the end of the script update.
    pub spawn_prefab: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        transform: *const AckeeTransform,
    ) -> AckeeEntity,
    /// Saves the game to a named slot at the end of the frame.
    pub request_save:
        unsafe extern "C" fn(host: *mut c_void, slot: *const c_char, length: usize) -> AckeeStatus,
    /// Loads the game from a named slot at the end of the frame (replacing the scene).
    pub request_load:
        unsafe extern "C" fn(host: *mut c_void, slot: *const c_char, length: usize) -> AckeeStatus,

    // ----- ABI 1.2 --------------------------------------------------------------------------
    // UI positions and sizes are in UI units: the screen is 720 units tall, (0, 0) top left.
    /// Mouse cursor position in UI units; false if the cursor is outside the game view.
    pub mouse_position: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec2) -> bool,
    /// Is the mouse button (`ACKEE_MOUSE_*`) held?
    pub mouse_down: unsafe extern "C" fn(host: *mut c_void, button: u32) -> bool,
    /// Was the mouse button pressed this frame?
    pub mouse_pressed: unsafe extern "C" fn(host: *mut c_void, button: u32) -> bool,
    /// A number in [0, 1) from the game's seeded random generator (the same sequence on every
    /// run of a scene).
    pub random: unsafe extern "C" fn(host: *mut c_void) -> f64,
    /// Screen size in UI units (the height is always 720).
    pub ui_screen_size: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec2),
    /// Draws a filled rectangle this frame.
    pub ui_rect:
        unsafe extern "C" fn(host: *mut c_void, rect: *const AckeeRect, color: *const AckeeColor),
    /// Draws a line of text this frame. `(x, y)` is the top of the line at its left, center
    /// or right edge (`ACKEE_ALIGN_*`); `size` is the line height in UI units.
    pub ui_text: unsafe extern "C" fn(
        host: *mut c_void,
        x: f32,
        y: f32,
        size: f32,
        color: *const AckeeColor,
        align: u32,
        text: *const c_char,
        length: usize,
    ),
    /// Draws an image file (relative to the asset directory) this frame.
    pub ui_image: unsafe extern "C" fn(
        host: *mut c_void,
        rect: *const AckeeRect,
        color: *const AckeeColor,
        path: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Emits particles from the entity's particle emitter at the end of the frame.
    pub particles_burst:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, count: u32) -> AckeeStatus,
    pub particles_set_emitting:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, emitting: bool) -> AckeeStatus,
    /// Plays a skeletal animation clip by name, cross-fading over `blend_seconds`.
    pub animation_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        blend_seconds: f32,
        looping: bool,
    ) -> AckeeStatus,
    pub animation_set_speed:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, speed: f32) -> AckeeStatus,
    /// Seconds into the current clip, or a negative number if the entity has no animator.
    pub animation_time: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> f32,
    /// Plays a named sprite sheet animation.
    pub sprite_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Shows a sprite sheet frame (stopping any sprite animation).
    pub sprite_set_frame:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, frame: u32) -> AckeeStatus,
    pub sprite_set_color: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        color: *const AckeeColor,
    ) -> AckeeStatus,
    pub sprite_set_flip: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        flip_x: bool,
        flip_y: bool,
    ) -> AckeeStatus,
    /// Starts a named profiler scope; close it with `profile_end` in the same callback.
    pub profile_begin: unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize),
    pub profile_end: unsafe extern "C" fn(host: *mut c_void),

    // ----- ABI 1.3 --------------------------------------------------------------------------
    /// Number of fixed simulation steps so far; inside `on_fixed_tick`, the current step
    /// (starting at 1).
    pub fixed_tick: unsafe extern "C" fn(host: *mut c_void) -> u64,
    /// Length of a fixed simulation step in seconds.
    pub fixed_step_seconds: unsafe extern "C" fn(host: *mut c_void) -> f32,
    /// The entity's transform relative to its parent (the world transform if it has none).
    pub get_local_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeTransform,
    ) -> AckeeStatus,
    /// Sets the entity's transform relative to its parent (adding a transform if missing).
    pub set_local_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeTransform,
    ) -> AckeeStatus,
    /// The entity's parent, or an entity with generation 0 if it has none.
    pub get_parent: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> AckeeEntity,
    /// Makes `parent` the entity's parent (appending it to the parent's children), or
    /// detaches it when `parent` has generation 0. With `keep_world_transform` the entity
    /// stays where it is; otherwise it keeps its local transform. Fails on cycles.
    pub set_parent: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        parent: AckeeEntity,
        keep_world_transform: bool,
    ) -> AckeeStatus,
    pub child_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// The child at `index`, or an entity with generation 0 if out of range.
    pub child_at:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, index: u32) -> AckeeEntity,

    // ----- ABI 1.4 --------------------------------------------------------------------------
    // These may be called with a null `host`, from anywhere (constructors and destructors
    // included): they only manage memory.
    /// Replaces a string's text (reusing its buffer when it fits).
    pub string_assign: unsafe extern "C" fn(
        host: *mut c_void,
        string: *mut AckeeString,
        data: *const c_char,
        length: usize,
    ),
    /// Frees a string's buffer, leaving it empty.
    pub string_release: unsafe extern "C" fn(host: *mut c_void, string: *mut AckeeString),
    /// Sets an array's length. New elements are zero bytes; elements past the new length
    /// are dropped without destructors (release what they own first).
    pub array_resize: unsafe extern "C" fn(
        host: *mut c_void,
        array: *mut AckeeArray,
        element_size: u32,
        element_align: u32,
        length: u32,
    ) -> AckeeStatus,
    /// Frees an array's buffer (without element destructors), leaving it empty.
    pub array_release: unsafe extern "C" fn(
        host: *mut c_void,
        array: *mut AckeeArray,
        element_size: u32,
        element_align: u32,
    ),
    /// Calls a function of a component (`Type` or `module.Type`) on an entity, in any
    /// language. Fails for unknown functions, mismatched arguments, and a component whose
    /// callback is running (a component can't call itself through the engine).
    pub call_function: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        component: AckeeStr,
        function: AckeeStr,
        args: *const AckeeValue,
        arg_count: u32,
        out: *mut AckeeValue,
    ) -> AckeeStatus,
    /// Emits an event declared by one of the entity's components. The engine delivers it
    /// after the current script update.
    pub event_emit: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        event: AckeeStr,
        args: *const AckeeValue,
        arg_count: u32,
    ) -> AckeeStatus,
    /// Reads a reflected property of a component on an entity. String values point into
    /// the component and stay valid until it changes.
    pub component_get_field: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        component: AckeeStr,
        field: AckeeStr,
        out: *mut AckeeValue,
    ) -> AckeeStatus,
    /// Writes a reflected property of a component on an entity.
    pub component_set_field: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        component: AckeeStr,
        field: AckeeStr,
        value: *const AckeeValue,
    ) -> AckeeStatus,

    // ----- ABI 1.5 --------------------------------------------------------------------------
    // Physics. Every function fails (or finds nothing) for an entity without a rigid body or
    // collider. Forces and torques act during the next fixed step only.
    /// A force (N) through the body's center of mass during the next fixed step.
    pub physics_add_force: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        force: *const AckeeVec3,
    ) -> AckeeStatus,
    /// A force (N) at a world-space point during the next fixed step.
    pub physics_add_force_at_point: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        force: *const AckeeVec3,
        point: *const AckeeVec3,
    ) -> AckeeStatus,
    /// A torque (N·m) during the next fixed step.
    pub physics_add_torque: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        torque: *const AckeeVec3,
    ) -> AckeeStatus,
    /// An impulse (N·s) at a world-space point, changing linear and angular velocity at once.
    pub physics_apply_impulse_at_point: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        impulse: *const AckeeVec3,
        point: *const AckeeVec3,
    ) -> AckeeStatus,
    /// An angular impulse (N·m·s) about the center of mass.
    pub physics_apply_torque_impulse: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        impulse: *const AckeeVec3,
    ) -> AckeeStatus,
    /// Radians per second about each world axis.
    pub angular_velocity_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeVec3,
    ) -> AckeeStatus,
    pub angular_velocity_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeVec3,
    ) -> AckeeStatus,
    /// The bit of the named collision layer (from `ackee.toml`), or 0 for an unknown name.
    /// OR the bits together for a mask.
    pub physics_layer_mask:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> u32,
    /// [`AckeeApi::raycast`] hitting only colliders on the layers in `mask`.
    pub raycast_layers: unsafe extern "C" fn(
        host: *mut c_void,
        origin: *const AckeeVec3,
        direction: *const AckeeVec3,
        max_distance: f32,
        exclude: AckeeEntity,
        mask: u32,
        out: *mut AckeeRayHit,
    ) -> bool,
    /// [`AckeeApi::overlaps`] keeping only colliders on the layers in `mask`.
    pub overlaps_layers: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        mask: u32,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// Sweeps a shape from `position` (with `rotation`) along `direction` for up to
    /// `max_distance` and reports the first solid collider it touches on the layers in
    /// `mask`; `exclude` may be a zero entity.
    pub shape_cast: unsafe extern "C" fn(
        host: *mut c_void,
        shape: *const AckeeShape,
        position: *const AckeeVec3,
        rotation: *const AckeeQuat,
        direction: *const AckeeVec3,
        max_distance: f32,
        exclude: AckeeEntity,
        mask: u32,
        out: *mut AckeeShapeHit,
    ) -> bool,
    /// The entity's joint position along or about an axis (`ACKEE_JOINT_AXIS_*`): meters or
    /// radians from where the joint started. Fails without a joint.
    pub joint_get_position: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        axis: u32,
        out: *mut f32,
    ) -> AckeeStatus,
    /// Retargets the motor on an axis of the entity's joint (meters or radians, and per
    /// second), keeping its stiffness and damping. Fails without a motor on that axis.
    pub joint_set_motor_target: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        axis: u32,
        target_position: f32,
        target_velocity: f32,
    ) -> AckeeStatus,

    // ----- ABI 1.6 --------------------------------------------------------------------------
    // Ragdolls. Every function fails for an entity without a ragdoll. Bones are numbered as
    // in the ragdoll asset (`ragdoll_bone_index` finds one by name; hits report the same
    // numbers).
    /// Switches a ragdoll's mode (`ACKEE_RAGDOLL_*`), blending the visible pose over
    /// `blend_seconds` (0 switches at once). `root_bone` names the partial mode's root bone
    /// (UTF-8, pointer and length) and is ignored by the other modes.
    pub ragdoll_set_mode: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        mode: u32,
        root_bone: *const c_char,
        root_bone_length: usize,
        blend_seconds: f32,
    ) -> AckeeStatus,
    /// The ragdoll's mode, blend and bone count.
    pub ragdoll_get_state: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeRagdollState,
    ) -> AckeeStatus,
    /// An impulse (N·s) on a bone at a world-space point, at the next fixed step.
    pub ragdoll_apply_impulse: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        bone: u32,
        impulse: *const AckeeVec3,
        point: *const AckeeVec3,
    ) -> AckeeStatus,
    /// Motor strength (0 to 1) for powered and partial modes, and the balance spring on the
    /// root bone (0 to 1).
    pub ragdoll_set_strength: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        strength: f32,
        balance: f32,
    ) -> AckeeStatus,
    /// A bone body's world pose after the last physics step (unit scale). Fails before the
    /// bodies exist (the first fixed step after the entity spawned).
    pub ragdoll_get_bone_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        bone: u32,
        out: *mut AckeeTransform,
    ) -> AckeeStatus,
    /// The number of a bone by its joint name, or -1.
    pub ragdoll_bone_index: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
    ) -> i32,
    /// Brings a fallen ragdoll back to its animation over `seconds`: plays the get-up clip
    /// for how it lies, moves the entity under its root bone and blends the pose.
    pub ragdoll_get_up:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, seconds: f32) -> AckeeStatus,
    /// [`AckeeApi::raycast_layers`] that also reports the ragdoll bone hit: `out_bone` gets
    /// the bone's number, or -1 when the hit collider isn't a bone.
    pub raycast_bone: unsafe extern "C" fn(
        host: *mut c_void,
        origin: *const AckeeVec3,
        direction: *const AckeeVec3,
        max_distance: f32,
        exclude: AckeeEntity,
        mask: u32,
        out: *mut AckeeRayHit,
        out_bone: *mut i32,
    ) -> bool,

    // ----- ABI 1.7 --------------------------------------------------------------------------
    // Networking. Without a session every machine is standalone: it has authority, controls
    // the entities no client owns, and RPCs run where they are called.
    /// This machine's role: an `ACKEE_NET_*` mode constant.
    pub net_mode: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// Whether this machine is a dedicated or listen server.
    pub net_is_server: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// This client's id once it has joined a server; `ACKEE_NET_SERVER` (0) otherwise.
    pub net_local_client: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// Whether this machine decides the entity's state: true on servers and in standalone
    /// play, false on clients (whose own entities are predicted, not decided).
    pub net_has_authority: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Whether this machine's player controls the entity: on a client, the entities it
    /// owns; on a listen server or in standalone play, the ones no client owns; on a
    /// dedicated server, none.
    pub net_is_locally_controlled:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// The id of the client that owns a replicated entity, `ACKEE_NET_SERVER` when no client
    /// does, or `ACKEE_NET_NO_OWNER` for an entity that is not replicated.
    pub net_owner: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// Hands a replicated entity to a client (or back to the server with
    /// `ACKEE_NET_SERVER`). Only a machine with authority may; clients learn of it.
    pub net_set_owner:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, owner: u32) -> AckeeStatus,
    /// Spawns a prefab (UTF-8 asset path, pointer and length) at `position` owned by `owner`,
    /// like `spawn_prefab`, and sends it to clients if it is replicated. The prefab is
    /// instantiated at the end of the frame. Only a machine with authority may.
    pub net_spawn: unsafe extern "C" fn(
        host: *mut c_void,
        prefab: *const c_char,
        prefab_length: usize,
        position: *const AckeeVec3,
        owner: u32,
        out: *mut AckeeEntity,
    ) -> AckeeStatus,
    /// Calls an RPC-flagged function of a component on an entity where its flags say it
    /// runs. Fails for functions without an RPC flag and for calls the engine refuses (a
    /// client calling another's server RPC, or a client or multicast RPC). When the call
    /// also runs here on the object whose callback is making it, the engine cannot call
    /// into that object: it sets `out_run_here` and the caller runs the function itself.
    pub net_call_rpc: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        component: AckeeStr,
        function: AckeeStr,
        args: *const AckeeValue,
        arg_count: u32,
        out_run_here: *mut bool,
    ) -> AckeeStatus,

    // ----- ABI 1.8 --------------------------------------------------------------------------
    // Terrain. Queries take a world position's X and Z and answer from the terrains' loaded
    // tiles; off every terrain, over a hole or on a tile that hasn't streamed in, there is no
    // answer. Where terrains overlap, the highest ground answers.
    /// The world height of the ground under (`x`, `z`): the height a ray straight down hits.
    /// False when there is no ground.
    pub terrain_height_at:
        unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32, out: *mut f32) -> bool,
    /// The upward unit normal of the ground under (`x`, `z`).
    pub terrain_normal_at:
        unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32, out: *mut AckeeVec3) -> bool,
    /// The splat layer with the most weight under (`x`, `z`) (for footstep sounds, say): its
    /// index in the terrain's manifest, or -1 without ground. Copies up to `capacity` bytes of
    /// the layer's UTF-8 name to `out_name` and writes its full length to `out_name_length`;
    /// either may be null.
    pub terrain_layer_at: unsafe extern "C" fn(
        host: *mut c_void,
        x: f32,
        z: f32,
        out_name: *mut c_char,
        capacity: usize,
        out_name_length: *mut usize,
    ) -> i32,
    /// ABI 1.10: sets the physical camera's focus distance, in metres, on `entity`. Fails
    /// where the entity has no camera or the camera has no physical section: a lens that does
    /// not exist cannot be focused.
    pub camera_set_focus_distance:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, metres: f32) -> AckeeStatus,
    /// ABI 1.10: sets the camera's exposure compensation, in stops. Positive opens up.
    pub camera_set_exposure_compensation:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, stops: f32) -> AckeeStatus,
    /// ABI 1.10: sets a global material parameter, the four floats at `value`. Every material
    /// that names it multiplies by the new value on the next frame, and none of them is
    /// rebuilt. A name nobody has used yet takes a slot of its own.
    pub material_parameter_set: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        value: *const f32,
    ) -> AckeeStatus,
    /// ABI 1.10: reads one back into the four floats at `value`. A parameter nobody has set
    /// reads as ones, because a material multiplying by an unset parameter is a material that
    /// has not changed.
    pub material_parameter_get: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        value: *mut f32,
    ) -> AckeeStatus,
    /// A named graphics setting, so a game can put its own options menu on screen (ABI 1.11).
    ///
    /// Settings are named rather than enumerated because the renderer keeps gaining them and a
    /// name costs no ABI. The names are `dynamic_gi`, `reflections`, `ray_traced_reflections`,
    /// `reflection_resolution` (0 half, 1 full), `ambient_occlusion`, `bloom`, `tonemapping`,
    /// `anti_aliasing`, `upscaler_quality`, `sharpness`, `ray_reconstruction`, `exposure`,
    /// `toon`, `outline`, `virtual_geometry_error`, `render_scale`, `frame_generation`,
    /// `dlss_model`, `dynamic_resolution`,
    /// `dynamic_resolution_budget`, `dynamic_resolution_min` and `dynamic_resolution_max`; a switch
    /// reads back 0 or 1.
    ///
    /// `motion_blur` is 0 off, or a strength on the scene's motion blur up to 2: its shutter
    /// times the strength, the default shutter (0.5) where the scene has none, and never more than
    /// a full one. 1 is the blur as set up. It is laid over the blend like `bloom`, so NaN hands
    /// it back to the scene.
    ///
    /// `anti_aliasing` is 0 off, 1 FXAA, 2 TAA, 3 FSR, 4 DLSS. On the Full tier FSR is the FSR 3.1
    /// port, and DLSS runs where it can -- an NVIDIA GPU, the `ackee_ngx` shim beside the
    /// executable, and only in the windowed player, the one host that offers it -- and falls back
    /// to FSR 3 elsewhere. Below the Full tier (or on a device that cannot run a temporal
    /// upscaler) both draw the scene at the quality mode's scale with TAA and upscale the
    /// tonemapped frame with FSR 1.
    ///
    /// `upscaler_quality` is how far below the output the scene is drawn: 0 Native (DLAA, or FSR's
    /// native anti-aliasing), 1 Quality (1.5x per axis), 2 Balanced (1.7x), 3 Performance (2x),
    /// 4 Ultra Performance (3x); DLSS draws at NGX's recommended size for the mode instead.
    /// `sharpness` is FSR's RCAS sharpening, 0 (off) to 1, 0.8 by default; DLSS ignores it.
    /// `render_scale` is the scene's size over the window's, 0.25 to 2, while the UI keeps the
    /// window's; while FSR or DLSS is chosen it reads the scale the upscaler draws at, and setting
    /// it overrides the quality mode's (and NGX's), up to 1.
    ///
    /// `ray_reconstruction` (0 or 1, on by default) lets DLSS denoise traced reflections with Ray
    /// Reconstruction where it can: DLSS drawing, ray-traced reflections on, and NVIDIA's library
    /// there. Everywhere else the engine's own denoiser runs and the switch changes nothing.
    ///
    /// `dlss_model` chooses the network DLSS Super Resolution runs: 0 Auto (NVIDIA's default
    /// for each quality mode, the default, which a new DLSS library may change), 1 Transformer
    /// (sharper and more stable), 2 CNN (NVIDIA's older, deprecated model: lighter, most of all on
    /// RTX 20 and 30 series cards). It is kept on every machine and acted on while DLSS draws,
    /// from the next frame, recreating NVIDIA's feature (one frame, its history reset). The
    /// read-only `dlss_model_active` says what runs: 1 Transformer, 2 CNN, 0 while DLSS does not
    /// draw; a CNN request that reads 1 was not taken (a DLSS library without the CNN model, or
    /// the NVIDIA app's model override). Ray Reconstruction has no CNN model:
    /// `ray_reconstruction_model_active` reads 1 (Transformer) while it draws, 0 otherwise, and
    /// while it draws `dlss_model` waits for Super Resolution.
    ///
    /// `frame_generation` (0 or 1, off by default) presents a generated frame between every two
    /// rendered ones: DLSS Frame Generation where DLSS draws and NGX offers it, FSR 3's otherwise.
    /// It is stored and read back on every host, but only the windowed player generates; headless
    /// runs, screenshots, the editor and parity keep it and never show a generated frame.
    ///
    /// `dynamic_resolution` (0 or 1, off by default) moves the render scale between
    /// `dynamic_resolution_min` and `dynamic_resolution_max` (render scales from 0.25 to 2; 0.5
    /// and 1 by default) to hold a GPU frame time of `dynamic_resolution_budget` milliseconds (1
    /// to 1000; 16.6 by default). Setting one bound past the other moves the other with it, and
    /// the numbers are kept while it is off. Like frame generation it is stored everywhere and
    /// acted on only by the windowed player, and not while it replays a recording, so reports and
    /// screenshots never depend on a GPU's speed. While an upscaler draws, the upper bound is at
    /// most 1 and the output size stays where it is. While the controller runs, `render_scale`
    /// reads the scale it chose, and a scale written by name waits until it stops.
    ///
    /// `upscaler_available_fsr` (always 1), `upscaler_available_dlss` and
    /// `upscaler_available_ray_reconstruction` are read-only: 1 where that feature runs as itself
    /// on this machine, 0 where asking for it falls back. So are `dlss_model_active` and
    /// `ray_reconstruction_model_active` (above), `frame_generation_available`, 1
    /// where this host would generate frames (a window, on the Full tier),
    /// `dynamic_resolution_scale`, the render scale in use: the controller's while it runs, and
    /// the fixed scale everywhere else, and `tier`, the rendering tier: 2 Full, 1 Downlevel.
    /// An unknown name reads 0 and writes false, so a game built
    /// against a later engine degrades rather than breaking.
    pub graphics_get:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> f32,
    /// Sets a named graphics setting. False if the name is unknown or read-only, the value is out
    /// of range, or the GPU cannot do it (ray tracing without ray queries, anything but the Full
    /// tier for GI and reflections).
    pub graphics_set: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        value: f32,
    ) -> bool,
    /// The size of the window the game is drawing into, in physical pixels (ABI 1.11).
    pub resolution_get: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec2),
    /// Asks the window for a size, in physical pixels. The request reaches the window at the
    /// end of the frame and the change arrives with the platform's own resize, so reading the
    /// resolution back in the same frame still gives the old one. False when the game has no
    /// window (a headless run, a server, or the editor's viewport).
    pub resolution_set: unsafe extern "C" fn(host: *mut c_void, width: u32, height: u32) -> bool,
    /// How far the mouse moved this frame, in the device's own counts (ABI 1.12).
    ///
    /// This is raw motion, not the cursor: it keeps arriving when the cursor is captured and
    /// pinned against the window's edge, which is what a first-person camera needs and what
    /// `mouse_position` cannot give.
    pub mouse_delta: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec2),
    /// Captures the mouse for the window - confined and hidden - or releases it. A game with
    /// menus releases it while they are up. The request reaches the window at the end of the
    /// frame; without a window it does nothing.
    pub mouse_capture: unsafe extern "C" fn(host: *mut c_void, captured: bool),
    /// Looks inside a save slot without loading it (ABI 1.12): false when the slot holds no
    /// save, otherwise true with the named global as it was saved (0 if the save has no such
    /// global) in `out`. A slot menu uses it to tell empty from used and to say what is in
    /// each. `name` may be empty and `out` null to ask only whether the slot exists.
    pub save_peek: unsafe extern "C" fn(
        host: *mut c_void,
        slot: *const c_char,
        slot_length: usize,
        name: *const c_char,
        name_length: usize,
        out: *mut f64,
    ) -> bool,
    /// Closes the game after this frame (ABI 1.12). A game that keeps Escape for its own menu
    /// (`close_on_escape = false`) has no other way out.
    pub quit: unsafe extern "C" fn(host: *mut c_void),
    /// Reads a player setting (ABI 1.13): a number kept between runs, apart from any save.
    /// False when nothing has been stored under the name, with `out` untouched, which is how a
    /// game tells "never set" from zero and knows to use its default.
    pub setting_get: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        out: *mut f64,
    ) -> bool,
    /// Stores a player setting (ABI 1.13). It can be read back at once, and is written to the
    /// save directory at the end of the frame. Not a number (NaN) removes it.
    pub setting_set:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize, value: f64),
    /// Puts the startup scene back as it was, at the end of the frame (ABI 1.13): every entity
    /// the scene file has, where the file has it, and the globals it names at the values it
    /// gives them. Globals the scene does not name keep their values, which is how gameplay
    /// tells the fresh scene why it was reloaded - a new game, or back to the menu. Player
    /// settings and graphics settings are not part of a scene and are untouched.
    pub scene_reload: unsafe extern "C" fn(host: *mut c_void),

    // ----- ABI 1.14 -------------------------------------------------------------------------
    // Characters: the animation graph an entity plays, the rig that corrects its pose, the
    // sockets things hang off, its blendshapes, its face and the variant it wears. Names and
    // paths are UTF-8 (pointer and length, not NUL-terminated), and paths are relative to the
    // asset directory as every path in a scene is.
    //
    // All of it is simulation, not drawing: none of these calls reads the renderer, so a
    // `--simulate` run does exactly what a windowed one does. Every call fails with
    // [`ACKEE_ERROR`] for a name that is not UTF-8, and each says below which component the
    // entity must have.
    /// Sets one parameter of the entity's animation graph, by the name the graph gives it.
    ///
    /// The value is an [`AckeeValue`], as reflection v2's `component_set_field` takes one, rather
    /// than a setter per type: a graph parameter is a named variable of one of a handful of
    /// types, which is the problem [`AckeeValue`] already exists for, and a union carries the
    /// text an enumerator's name needs where typed setters would not. `BOOL`, `I32`, `F32`,
    /// `VEC2`, `VEC3` and `STRING` are the types a parameter can hold; an enumerator is set by
    /// its name as a `STRING`.
    ///
    /// Fails for an entity with no animation graph, a name the graph has not got, a value of
    /// the wrong type for that parameter, and a type this call does not carry.
    pub animation_set_parameter: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        value: *const AckeeValue,
    ) -> AckeeStatus,
    /// Reads one parameter back into `out`. A `STRING` value points at text the engine keeps
    /// until the current script update finishes, exactly as `component_get_field` does.
    ///
    /// Fails for an entity with no animation graph and a name the graph has not got; `out` is
    /// then untouched.
    pub animation_get_parameter: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        out: *mut AckeeValue,
    ) -> AckeeStatus,
    /// Swaps the animation graph the entity plays, keeping the clips it can play. Parameters
    /// start at the new graph's defaults, because the two graphs are different programs and a
    /// name that is in both may mean something else.
    ///
    /// Fails for an entity with no animation graph, and for a file that will not load or
    /// compile (which is logged); the entity then keeps the graph it had.
    pub animation_play_graph: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// The state a machine of the entity's animation graph is in, by the name the graph gives
    /// the machine. Writes up to `capacity` bytes of the state's UTF-8 name to `out` (which may
    /// be null to ask only for the length) and returns the full length.
    ///
    /// Zero for an entity with no animation graph, a machine the graph has not got, and a
    /// machine no tick has reached yet — the same answer for all three, because a name that is
    /// not being played is not a name to act on.
    pub animation_state: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        machine: *const c_char,
        length: usize,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Points a chain of the entity's rig at a world-space position, and at a world-space
    /// rotation when `rotation` is not null. `weight` is how much of the way there the chain
    /// goes; zero releases it, as [`AckeeApi::ik_clear_target`] does.
    ///
    /// The target is held in world space and converted into the character's space every step, so
    /// a character walking past a handle keeps reaching for the handle. Fails for an entity with
    /// no rig, a chain the rig has not got, and a null `position`.
    pub ik_set_target: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        chain: *const c_char,
        length: usize,
        position: *const AckeeVec3,
        rotation: *const AckeeQuat,
        weight: f32,
    ) -> AckeeStatus,
    /// Releases a chain, so the animation alone decides where it is again. Fails for an entity
    /// with no rig and a chain the rig has not got.
    pub ik_clear_target: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        chain: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Puts a chain's end on another entity's socket — a hand on the grip of a rifle another
    /// character is holding — and keeps it there as both move. The socket is resolved every
    /// step, so the two entities need not spawn in any particular order and `other` may not
    /// exist yet.
    ///
    /// Fails for an entity with no rig and a chain the rig has not got.
    pub ik_set_target_socket: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        chain: *const c_char,
        chain_length: usize,
        other: AckeeEntity,
        socket: *const c_char,
        socket_length: usize,
        weight: f32,
    ) -> AckeeStatus,
    /// Turns a look-at chain of the entity's rig towards a world-space point, by `weight` of the
    /// way and within the chain's own limits. Fails for an entity with no rig, a chain the rig
    /// has not got, and a null `target`.
    pub look_at: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        chain: *const c_char,
        length: usize,
        target: *const AckeeVec3,
        weight: f32,
    ) -> AckeeStatus,
    /// Stops a look-at chain looking. Fails only for an entity with no rig: clearing a chain
    /// that is not looking is what the caller asked for either way.
    pub look_at_clear: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        chain: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Turns foot placement on or off: the feet follow the ground under them rather than the
    /// clip's flat floor. Fails for an entity with no rig.
    pub foot_placement_set:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, enabled: bool) -> AckeeStatus,
    /// Where one of the entity's sockets is in world space, from the pose after everything that
    /// changes it (the graph, the face, the rig and a ragdoll's read-back). `name` is a joint of
    /// the entity's skeleton or a socket its character file names; either output may be null.
    ///
    /// This is what to ask before spawning a muzzle flash or parenting a torch. Fails for an
    /// entity with no animator, and for a name that is neither a joint nor a named socket.
    pub socket_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        out_position: *mut AckeeVec3,
        out_rotation: *mut AckeeQuat,
    ) -> AckeeStatus,
    /// Holds one of the model's blendshapes at `weight`, by the target's own name. A negative
    /// weight releases it.
    ///
    /// Where the target is one of the fifty-two ARKit shapes and the entity has a face, the
    /// weight goes on the face's manual layer, which is written after the animation every step,
    /// so it holds over a clip and over a performance. Any other target is written straight into
    /// the entity's weights, where the next clip- or face-driven write to that target replaces
    /// it — which is no loss for a body slider, because nothing else drives one.
    ///
    /// Fails for an entity with no blendshapes and a target the model has not got.
    pub morph_set_weight: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        weight: f32,
    ) -> AckeeStatus,
    /// The weight a blendshape is at after the last step, whatever set it. Zero for an entity
    /// with no blendshapes and a target the model has not got, because a shape nobody is driving
    /// and a shape that does not exist look the same on the character.
    pub morph_get_weight: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
    ) -> f32,
    /// Holds one ARKit shape of the entity's face at `weight`, over whatever is playing. A
    /// negative weight releases it. Fails for an entity with no face, and for a name that is not
    /// one of the fifty-two ARKit shapes.
    pub face_set_weight: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        weight: f32,
    ) -> AckeeStatus,
    /// Plays a `*.facecap.ron` on the entity's face from its start. Fails for an entity with no
    /// face, and for a file that will not load (which is logged); the face then keeps doing what
    /// it was doing.
    pub face_play_performance: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
        looping: bool,
    ) -> AckeeStatus,
    /// Stops whatever the face is playing; it falls back to blinking. Fails for an entity with
    /// no face.
    pub face_stop: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> AckeeStatus,
    /// Wears one of the model's material variants — a uniform, a season, a faction's colours.
    ///
    /// Which outfit a character has on is simulation: the variant is recorded on the character
    /// whether or not anything is drawing, and a run that is drawing also rebuilds the entity's
    /// materials. Fails for an entity that is not a character and for a variant its model has
    /// not got.
    pub character_set_variant: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// How many clip events (footsteps, the frame a sword connects) the entity's animation graph
    /// fired during its most recent evaluation.
    ///
    /// The events are **polled**, not delivered. A callback would have to be pushed at gameplay in
    /// whatever language it is written and in whatever order the schedule happens to run, and the
    /// order two modules saw the same footstep in would then be the order their types were loaded
    /// in; a count and an index are the same in every language and the same on every run, which is
    /// what a replay and a `--simulate` run are made of.
    ///
    /// They are the last evaluation's, and they stay readable until that entity's graph is
    /// evaluated again — one fixed step, whether or not anything read them. Gameplay runs its
    /// fixed tick *before* the animation graphs of that same step, so a component polling in
    /// `on_fixed_tick` sees the step before's events, and one polling in `on_tick` sees those of
    /// the last fixed step of the frame. Either way every event is offered exactly once, because
    /// nothing else empties the list.
    ///
    /// Zero for an entity with no animation graph, which is the same answer as a graph that fired
    /// nothing: an entity that cannot have a footstep and one that did not take a step both have
    /// no footstep to act on.
    pub animation_event_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// One of those events, by its position in the order they fired.
    ///
    /// Writes up to `clip_capacity` bytes of the clip's UTF-8 name to `clip_out` and up to
    /// `name_capacity` bytes of the event's own name to `name_out`, and reports each full length
    /// through `out_clip_len` and `out_name_len` where those are not null — so a caller asks with
    /// both buffers null for the lengths, allocates, and asks again. Either buffer may be null on
    /// its own; a caller that only wants the name need not spell the clip out.
    ///
    /// Fails for an entity with no animation graph and for an index at or past
    /// [`AckeeApi::animation_event_count`]; nothing is then written and neither length is set.
    pub animation_event: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        index: u32,
        clip_out: *mut c_char,
        clip_capacity: usize,
        name_out: *mut c_char,
        name_capacity: usize,
        out_clip_len: *mut usize,
        out_name_len: *mut usize,
    ) -> AckeeStatus,
    /// Sets the wind every groom and every garment in the world feels, in metres a second, world
    /// space. It takes effect on the next fixed tick.
    ///
    /// Wind is **weather, not a per-entity force**: there is one of it, a scene's
    /// `environment.wind` only says what it starts at, and a fan, a storm or a passing lorry is
    /// gameplay moving that one number. So this takes no entity, and a game that wants wind that
    /// falls off with distance works the falloff out itself and sets what the character in shot
    /// should feel.
    ///
    /// It is simulation: hair and cloth are stepped on the fixed tick whether or not anything is
    /// drawing, so a `--simulate` run feels the same wind a windowed one does and hashes the same
    /// strands. Fails for a null pointer and for a vector that is not finite, which would reach
    /// every particle of every simulation in one tick; the wind is then unchanged.
    pub wind_set: unsafe extern "C" fn(host: *mut c_void, wind: *const AckeeVec3) -> AckeeStatus,
    /// The wind in force, which is still air where nothing has set any. Fails only for a null
    /// `out`.
    pub wind_get: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec3) -> AckeeStatus,
    // ----- ABI 1.15: the weather, the clock and looping sounds ----------------------------
    /// The weather in force, as [`AckeeWeather`]: the values this tick, not the targets.
    ///
    /// False for a scene with no weather (`environment.weather` absent) and for a null `out`,
    /// which are the same answer a game should give either way — nothing is raining.
    pub weather_get: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeWeather) -> bool,
    /// Sends the weather towards `targets` over `seconds`, every field at once.
    ///
    /// Each of the ten continuous fields becomes the target of a transition; the clock, the
    /// latitude and the date are not weather but where and when the scene is, so they snap.
    /// Passing zero seconds snaps everything, which is what a load and a cutscene cut want.
    /// The usual way to use it is to read the state, change the fields the game cares about
    /// and pass it back, so that the ones it does not care about ask for what they already
    /// have and do not move.
    ///
    /// **Authority only.** A client gets `false` and a warning: the server owns the weather
    /// and a client that set its own would be corrected by the next message a second later,
    /// which looks like a bug rather than like a rule. Gameplay that wants weather from a
    /// client asks the server for it through an RPC.
    ///
    /// Also false for a scene with no weather, a null pointer, and any field that is not
    /// finite — in which case nothing at all is set, rather than half of it.
    pub weather_set:
        unsafe extern "C" fn(host: *mut c_void, targets: *const AckeeWeather, seconds: f32) -> bool,
    /// Applies a `*.weather.ron` preset by name (`"storm"`, `"blizzard"`) over `seconds`,
    /// which sends the fields it names towards its values and blends its look in over the
    /// same time. Fields the preset does not name are left alone.
    ///
    /// Authority only, on the same terms as [`AckeeApi::weather_set`]. Also false for a
    /// scene with no weather and for a preset that will not load, which is logged.
    pub weather_set_preset: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        seconds: f32,
    ) -> bool,
    /// Local solar time in hours, 0 to 24; zero in a scene with no weather.
    pub time_of_day_get: unsafe extern "C" fn(host: *mut c_void) -> f32,
    /// Moves the clock, wrapping anything outside the day. The time of day cuts rather than
    /// eases: "it is now dusk" is a cut.
    ///
    /// Authority only, on the same terms as [`AckeeApi::weather_set`]; also false for a scene
    /// with no weather and for an hour that is not finite.
    pub time_of_day_set: unsafe extern "C" fn(host: *mut c_void, hours: f32) -> bool,
    /// A unit vector from the ground towards the sun, where the clock, the latitude and the
    /// date put it. Below the horizon its `y` is negative, which is how to tell night from
    /// day without a second call. False for a scene with no weather and a null `out`.
    pub sun_direction: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec3) -> bool,
    /// How many weather events this fixed step raised: a change of what the weather is being
    /// asked for, and a bolt for each strike.
    ///
    /// **Polled, not delivered**, for exactly the reasons the clip events are (see
    /// [`AckeeApi::animation_event_count`]): a callback would reach the modules in whatever
    /// order they were loaded in, and a count and an index are the same in every language and
    /// on every run, which is what a replay and a `--simulate` run are made of. There is a
    /// second reason here: the weather happens to the world rather than to an entity, so there
    /// is no entity to call a callback *on*. Anything that cares polls.
    ///
    /// The list stands for the whole fixed step, whatever reads it, and is rebuilt at the
    /// start of the next one, so every component sees the same events in the same order.
    /// Gameplay's fixed tick runs before the weather of that same step, so a component polling
    /// in `on_fixed_tick` sees the step before's events. Zero in a scene with no weather.
    pub weather_event_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// One of those events, by its place in the order they were raised. False for an index at
    /// or past [`AckeeApi::weather_event_count`] and for a null `out`; nothing is then written.
    pub weather_event:
        unsafe extern "C" fn(host: *mut c_void, index: u32, out: *mut AckeeWeatherEvent) -> bool,
    /// Starts a looping sound on the effects bus and returns the handle to change it with.
    /// `path` is relative to the asset directory, as a one-shot's is. Zero means the loop was
    /// not started — a path that is not valid UTF-8, or a world with no audio at all — and is
    /// a handle nothing will ever answer to, so passing it on is harmless.
    ///
    /// The loop starts at the end of the frame, with every other audio change, in the order
    /// they were asked for; the handle comes back at once so that gameplay can fade what it
    /// just started in the next line it writes. Loops, their volumes and their stops are all
    /// recorded in the game report, so a `--simulate` run says what it played.
    pub sound_play_loop: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        volume: f32,
    ) -> u32,
    /// Sets a loop's volume at once. A handle that names no loop is ignored.
    pub sound_set_volume: unsafe extern "C" fn(host: *mut c_void, handle: u32, volume: f32),
    /// Stops a loop, fading out over `fade_seconds` first (zero stops at once). A handle that
    /// names no loop is ignored, so stopping twice is safe.
    pub sound_stop: unsafe extern "C" fn(host: *mut c_void, handle: u32, fade_seconds: f32),

    // ----- ABI 1.16 -------------------------------------------------------------------------
    /// Replaces the scene with another scene file, at the end of the frame (ABI 1.16): a game
    /// with more than one level going from one to the next. `path` is UTF-8 (pointer and
    /// length, not NUL-terminated) and relative to the asset directory, as every path in a
    /// scene is.
    ///
    /// It is [`AckeeApi::scene_reload`] with a different file: every entity goes, the file's
    /// come, the globals the file names take its values and the ones it does not name are
    /// carried over - which is how the level that is leaving tells the one that is arriving
    /// what the player is carrying. The file that was loaded becomes the scene `scene_reload`
    /// puts back, so "restart" restarts the level being played and not the one the game
    /// started on. A load of a save asked for in the same frame comes after it and wins.
    ///
    /// Fails, and asks for nothing, for a null or empty path and for one that is not UTF-8.
    /// A file that is missing or does not parse is found out at the end of the frame, when it
    /// is read: the error is logged and the scene is left as it was.
    pub scene_load:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> AckeeStatus,

    // ----- ABI 1.17: gamepads -------------------------------------------------------------
    // `pad` is `ACKEE_PAD_PLAYER` (0) for the player's pad, the one used last, or 1 to 8 for
    // a pad by its slot. A pad that is not there reads as nothing held and every axis at
    // rest. Everything a pad does is recorded and replayed with the keyboard and mouse.
    /// How many pads are connected.
    pub pad_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// Is the pad connected? For `ACKEE_PAD_PLAYER`: is there any pad at all.
    pub pad_connected: unsafe extern "C" fn(host: *mut c_void, pad: u32) -> bool,
    /// Is the button (an `ACKEE_PAD_BUTTON_*` constant) held?
    pub pad_button_down: unsafe extern "C" fn(host: *mut c_void, pad: u32, button: u32) -> bool,
    /// Was the button pressed this frame? A press and a release between two frames still
    /// counts.
    pub pad_button_pressed: unsafe extern "C" fn(host: *mut c_void, pad: u32, button: u32) -> bool,
    /// Was the button released this frame?
    pub pad_button_released: unsafe extern "C" fn(host: *mut c_void, pad: u32, button: u32) -> bool,
    /// An axis (an `ACKEE_PAD_AXIS_*` constant) with the deadzones applied: a stick axis in
    /// [-1, 1], up and right positive, a trigger in [0, 1]. Zero for no pad.
    pub pad_axis: unsafe extern "C" fn(host: *mut c_void, pad: u32, axis: u32) -> f32,
    /// A stick (`ACKEE_PAD_STICK_LEFT` or `_RIGHT`) as a vector: the radial deadzone applied
    /// and rescaled so that its length runs from 0 just past the deadzone to 1 at full
    /// deflection, up and right positive, **no response curve**. A game shapes it itself
    /// (look sensitivity, acceleration, aim assist): the engine imposes none.
    pub pad_stick:
        unsafe extern "C" fn(host: *mut c_void, pad: u32, stick: u32, out: *mut AckeeVec2),
    /// Whose labels the pad's buttons carry (`ACKEE_PAD_FAMILY_*`), for button prompts;
    /// `ACKEE_PAD_FAMILY_NONE` without one.
    pub pad_family: unsafe extern "C" fn(host: *mut c_void, pad: u32) -> u32,
    /// Rumbles the pad: the heavy, low-frequency motor and the light, high-frequency one from
    /// 0 to 1, for `seconds` (at most 10). It replaces what the pad was doing, so zeroes stop
    /// it. False when there is no such pad; true otherwise, whether or not the pad can rumble
    /// (a replay, a headless run and a pad without motors all accept it and feel nothing).
    pub pad_rumble: unsafe extern "C" fn(
        host: *mut c_void,
        pad: u32,
        strong: f32,
        weak: f32,
        seconds: f32,
    ) -> bool,
    /// Sets the deadzones every pad is read with: the stick's radial deadzone (default 0.15)
    /// and how far a trigger is pulled to count as a button (default 0.3). They are clamped
    /// to [0, 0.9] and [0.05, 1]; an options menu can offer them.
    pub pad_set_deadzones:
        unsafe extern "C" fn(host: *mut c_void, stick_deadzone: f32, trigger_threshold: f32),
    /// What the player last touched (`ACKEE_INPUT_DEVICE_*`): a key, a mouse button, the wheel
    /// or a real mouse movement make it the keyboard and mouse; a pad button, a stick pushed
    /// well over or a trigger pulled make it a pad. A game switches its prompts on it.
    pub last_input_device: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// The name of the `index`-th binding the project's input map gives an action or axis on a
    /// device (`ACKEE_INPUT_DEVICE_*`), for a button prompt: a key code (`Space`, `KeyE`), a
    /// mouse button (`MouseLeft`), a pad button (`PadSouth`, `PadRightBumper`, `PadDPadUp`),
    /// a pad axis direction (`PadRightTrigger`, `PadLeftStickUp`) or, for an axis's analog
    /// input, a stick (`PadLeftStick`). Writes up to `capacity` bytes of UTF-8 to `out` (not
    /// NUL-terminated) and returns the full length; 0 when there is no such binding.
    pub input_binding_name: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        device: u32,
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// How far the mouse wheel turned this frame, in lines (notches): `y` positive for the
    /// wheel turned away from the player, `x` positive for right on a tilting wheel or a
    /// touchpad. A touchpad's pixel scrolling comes as fractions of a line. Recorded and
    /// replayed like every other input.
    pub mouse_wheel: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec2),

    // ----- ABI 1.18: navigation -----------------------------------------------------------
    // A scene with `environment.navigation` has a mesh (or, for a flyer, a grid) per agent
    // type; a scene without one answers every call below as "nothing found". `agent` is what
    // `nav_agent` returned. Reads are safe in a parallel tick; the calls that change
    // navigation are refused there like other writes.
    /// The index of the scene's agent type called `name` (UTF-8, pointer and length), or -1
    /// when the scene has no navigation or no such type.
    pub nav_agent:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> i32,
    /// Finds a path for `agent` from `from` to `to`, each snapped to the mesh nearby. Writes up
    /// to `capacity` points to `out` and the full number of points to `count` (which may be
    /// more than `capacity`: call again with room for them). Returns `ACKEE_NAV_PATH_NONE` when
    /// there is no path at all (no navigation, or `from` is nowhere near the mesh),
    /// `ACKEE_NAV_PATH_COMPLETE` when it reaches `to`, and `ACKEE_NAV_PATH_PARTIAL` when `to`
    /// cannot be reached and the path ends at the nearest point that can.
    pub nav_find_path: unsafe extern "C" fn(
        host: *mut c_void,
        agent: i32,
        from: *const AckeeVec3,
        to: *const AckeeVec3,
        out: *mut AckeeNavPoint,
        capacity: u32,
        count: *mut u32,
    ) -> u32,
    /// The point on `agent`'s mesh nearest `point` within the box of half-size `extents`.
    pub nav_nearest_point: unsafe extern "C" fn(
        host: *mut c_void,
        agent: i32,
        point: *const AckeeVec3,
        extents: *const AckeeVec3,
        out: *mut AckeeVec3,
    ) -> bool,
    /// A random point reachable from `center` whose polygon is within `radius` of it, chosen
    /// by area from `seed`: the same seed gives the same point, so a replay repeats it.
    pub nav_random_point: unsafe extern "C" fn(
        host: *mut c_void,
        agent: i32,
        center: *const AckeeVec3,
        radius: f32,
        seed: u64,
        out: *mut AckeeVec3,
    ) -> bool,
    /// Walks the floor (a flyer: flies) from `from` towards `to`. Returns true when it meets a
    /// wall first, writing where and the wall's normal (facing back along the walk) to `out`;
    /// false when it reaches `to` or there is no navigation.
    pub nav_raycast: unsafe extern "C" fn(
        host: *mut c_void,
        agent: i32,
        from: *const AckeeVec3,
        to: *const AckeeVec3,
        out: *mut AckeeNavHit,
    ) -> bool,
    /// The height of the floor under `point` nearest its own height (a flyer: the top of the
    /// solid under it).
    pub nav_height: unsafe extern "C" fn(
        host: *mut c_void,
        agent: i32,
        point: *const AckeeVec3,
        out: *mut f32,
    ) -> bool,
    /// The id of the area called `name` (`walkable`, `water`, ...), or -1.
    pub nav_area:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> i32,
    /// Sets what walking a metre through `area` costs `agent`. A negative cost keeps it out of
    /// the area altogether; a cost of zero or more lets it back in, at that cost (at least a
    /// thousandth). Fails for an agent or area that is not there.
    pub nav_set_area_cost:
        unsafe extern "C" fn(host: *mut c_void, agent: i32, area: i32, cost: f32) -> AckeeStatus,
    /// Switches the off-mesh link on `link`'s `nav_link` section on or off: a lift whose car is
    /// on another floor. A disabled link is not searched. Fails for an entity with no link.
    pub nav_set_link_enabled:
        unsafe extern "C" fn(host: *mut c_void, link: AckeeEntity, enabled: bool) -> AckeeStatus,
    /// Asks for the navigation inside the box to be rebuilt from the scene as it is: a gate
    /// despawned, a wall raised. Served once this frame's despawns are done, before the next
    /// frame; every agent type's tiles in the box are rebaked and the version goes up.
    pub nav_rebuild: unsafe extern "C" fn(
        host: *mut c_void,
        min: *const AckeeVec3,
        max: *const AckeeVec3,
    ) -> AckeeStatus,
    /// The navigation's version: it goes up every time a rebuild is served. A path found at
    /// one version can be checked with `nav_path_stale`.
    pub nav_version: unsafe extern "C" fn(host: *mut c_void) -> u64,
    /// Whether any of `agent`'s navigation under the path's points was rebuilt after
    /// `version`: re-path when it was.
    pub nav_path_stale: unsafe extern "C" fn(
        host: *mut c_void,
        agent: i32,
        points: *const AckeeNavPoint,
        count: u32,
        version: u64,
    ) -> bool,

    // ----- ABI 1.19: reverb on a bus -------------------------------------------------------
    // Every bus carries a reverb, off until something turns it up. The scene's `reverb_zone`s
    // drive the ambience and effects buses from where the active camera stands; these two
    // calls take a bus from the zones and give it back. Both apply at the end of the frame,
    // with every other audio change, and are recorded in the game report
    // (`bus sfx reverb 0.25 0.55 0.6 0.008 0.5`). Refused in a parallel tick.
    /// Sends `bus` (an `ACKEE_BUS_*` constant)'s reverb towards new settings, linearly over
    /// `seconds` (zero for at once), and keeps the zones off the bus until
    /// `sound_clear_reverb`. `mix` is dry to wet, 0 to 1, at equal power (0 turns the reverb
    /// off); `feedback` the decay, 0 to 0.98 (0.55 is a short tunnel, about 0.35 s; 0.88 a
    /// cavern, about 1.7 s); `damping` how much faster the highs die, 0 to 1; `pre_delay`
    /// the seconds before the reverb starts, 0 to 0.25. Out-of-range numbers are clamped.
    /// [`ACKEE_ERROR`] for a bus that is not one.
    pub sound_set_reverb: unsafe extern "C" fn(
        host: *mut c_void,
        bus: u32,
        mix: f32,
        feedback: f32,
        damping: f32,
        pre_delay: f32,
        seconds: f32,
    ) -> AckeeStatus,
    /// Hands `bus`'s reverb back to the scene's reverb zones, easing over `seconds` to what
    /// they give it (no reverb for the master and music buses, which the zones never drive).
    /// [`ACKEE_ERROR`] for a bus that is not one.
    pub sound_clear_reverb:
        unsafe extern "C" fn(host: *mut c_void, bus: u32, seconds: f32) -> AckeeStatus,

    // ----- ABI 1.20: the window's mode and the monitors --------------------------------------
    // What a game's display options are made of. Only the windowed player has a window: in a
    // headless run, a server or the editor's viewport every call answers false or zero. The
    // monitors are read when the window opens, and again when it changes mode or scale or
    // comes back into focus. Refused in a parallel tick.
    /// How the window covers the screen now, in `out`: its mode, the monitor it is on, its
    /// inside in physical pixels and the refresh of the display mode in force there. False
    /// without a window, with `out` untouched.
    pub window_mode_get: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeWindowMode) -> bool,
    /// Asks for a window mode. The request reaches the window at the end of the frame, like
    /// `resolution_set`; reading the mode back in the same frame still gives the old one.
    ///
    /// The windowed modes take `width` by `height` (zero keeps the window's size), no larger
    /// than the monitor, and move into the middle of the monitor when it or the mode changes.
    /// Borderless fullscreen covers the monitor at the desktop's display mode. Exclusive
    /// fullscreen switches the monitor to the display mode nearest the size and refresh asked
    /// for (the desktop's where they are zero); where the platform refuses it, the window is
    /// borderless fullscreen instead, which `window_mode_get` then says.
    ///
    /// False without a window, for a mode that is not one of `ACKEE_WINDOW_*`, a monitor that
    /// is not in the list (other than [`ACKEE_MONITOR_CURRENT`]), and a size with one side zero.
    pub window_mode_set:
        unsafe extern "C" fn(host: *mut c_void, mode: *const AckeeWindowMode) -> bool,
    /// How many monitors there are; zero without a window.
    pub monitor_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// The monitor at `index` in `out`, and up to `name_capacity` bytes of its UTF-8 name
    /// (the monitor's own where the platform has it, `DELL U2720Q`) in `name_out`, with the
    /// name's full length in `out_name_len`. `out`, `name_out` and `out_name_len` may each be
    /// null. False for an index past the last monitor, with nothing written.
    pub monitor_get: unsafe extern "C" fn(
        host: *mut c_void,
        index: u32,
        out: *mut AckeeMonitor,
        name_out: *mut c_char,
        name_capacity: usize,
        out_name_len: *mut usize,
    ) -> bool,
    /// How many display modes exclusive fullscreen can switch `monitor` to: each size and
    /// refresh once, whatever colour depths the platform lists. Zero for a monitor that is not
    /// there, and without a window.
    pub display_mode_count: unsafe extern "C" fn(host: *mut c_void, monitor: u32) -> u32,
    /// One of them in `out`: smallest first, and each size's refresh rates slowest first.
    /// False for a monitor or index that is not there, with `out` untouched.
    pub display_mode_get: unsafe extern "C" fn(
        host: *mut c_void,
        monitor: u32,
        index: u32,
        out: *mut AckeeDisplayMode,
    ) -> bool,
    /// What the player agreed to share (ABI 1.21). `kind` is [`ACKEE_CONSENT_CRASH_REPORTS`] or
    /// [`ACKEE_CONSENT_TELEMETRY`]; the answer is [`ACKEE_CONSENT_GRANTED`],
    /// [`ACKEE_CONSENT_REFUSED`] or [`ACKEE_CONSENT_UNSET`] (not asked yet, or not a kind). Kept
    /// in the player's settings as `privacy.crash_reports` and `privacy.telemetry`, so it lasts
    /// between runs and reads the same through `setting_get`.
    pub consent_get: unsafe extern "C" fn(host: *mut c_void, kind: u32) -> i32,
    /// Records the player's answer in their settings, written at the end of the frame: crash
    /// reports from earlier runs start being sent and telemetry recorded from then on, and
    /// refusing or withdrawing telemetry deletes what it had queued. False for a kind that is
    /// not one, or a run without player settings; refused in a parallel tick.
    pub consent_set: unsafe extern "C" fn(host: *mut c_void, kind: u32, granted: bool) -> bool,
    /// How many crash reports earlier runs left unsent: for a prompt that says the game closed
    /// unexpectedly last time. Zero where crash reports are not set up.
    pub crash_reports_pending: unsafe extern "C" fn(host: *mut c_void) -> u32,

    // ----- ABI 1.22 -------------------------------------------------------------------------
    /// Plays a sound at a point in the world (ABI 1.22) and returns its handle, heard from the
    /// active camera: panned by which side of the camera it is on and quieter with distance, as
    /// `spatial` says (null for the defaults: 1 m to 50 m, inverse rolloff, the effects bus, a
    /// one-shot). `path` is UTF-8 (pointer and length) relative to the asset directory.
    ///
    /// It starts at the end of the frame with every other audio change and goes in the game
    /// report's sound lines with its position. The handle names it to [`AckeeApi::sound_attach`]
    /// and, for a loop, to [`AckeeApi::sound_set_volume`] and [`AckeeApi::sound_stop`]. Zero
    /// when it was not started: a path that is not UTF-8, a position that is not finite, a
    /// world with no audio, or a parallel tick.
    pub sound_play_at: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        position: *const AckeeVec3,
        volume: f32,
        spatial: *const AckeeSoundSpatial,
    ) -> u32,
    /// Makes a positional sound follow an entity: it is where the entity is at the end of every
    /// frame from this one on. When the entity goes the sound stays where it last was.
    /// `ACKEE_ERROR` for an entity that is not alive or a handle that is zero; a handle that
    /// names no positional sound is otherwise ignored.
    pub sound_attach:
        unsafe extern "C" fn(host: *mut c_void, handle: u32, entity: AckeeEntity) -> AckeeStatus,
    /// Loads a font file (TrueType or OpenType, UTF-8 path relative to the asset directory, from
    /// the disk or a pack) for the text calls, and returns its id: the same id for the same
    /// path. Characters it lacks are drawn from the project's fallback fonts (`[ui] fonts`) and
    /// then Hack. [`ACKEE_FONT_DEFAULT`] when the file cannot be read or is not a font, so text
    /// still draws.
    pub ui_font: unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> u32,
    /// Draws text this frame in a font (an id from [`AckeeApi::ui_font`], or
    /// [`ACKEE_FONT_DEFAULT`]), kerned, broken at `\n` and wrapped at `max_width` UI units
    /// (zero or less for no wrapping) between words, a word longer than the width on a line of
    /// its own. `(x, y)` is the top of the first line at its left, center or right edge
    /// (`ACKEE_ALIGN_*`, each line aligned on its own); `size` is the line height. Wrapped the
    /// same way [`AckeeApi::ui_measure_text`] measures.
    pub ui_text_box: unsafe extern "C" fn(
        host: *mut c_void,
        font: u32,
        x: f32,
        y: f32,
        size: f32,
        max_width: f32,
        color: *const AckeeColor,
        align: u32,
        text: *const c_char,
        length: usize,
    ),
    /// The size in UI units that [`AckeeApi::ui_text_box`] would draw text at: the widest line,
    /// and the line height times the lines. Measured in UI units, so the answer does not depend
    /// on the window.
    pub ui_measure_text: unsafe extern "C" fn(
        host: *mut c_void,
        font: u32,
        size: f32,
        text: *const c_char,
        length: usize,
        max_width: f32,
        out: *mut AckeeVec2,
    ),
    /// Clips every UI draw after it this frame (rectangles, text, images) to a rectangle in UI
    /// units, or stops clipping for null.
    pub ui_set_clip: unsafe extern "C" fn(host: *mut c_void, rect: *const AckeeRect),
    /// The text the player typed this frame, from the keyboard and the IME, as UTF-8: writes up
    /// to `capacity` bytes to `out` (not NUL-terminated) and returns the full length. Control
    /// characters are left out (Backspace and Enter are keys). Recorded and replayed with the
    /// rest of the input.
    pub input_text:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,
    /// Turns the IME on while a text field has focus, and off again: off during play, because
    /// an active Japanese or Chinese IME takes the keys a game moves with. Off until asked for;
    /// the window applies it at the end of the frame.
    pub input_text_capture: unsafe extern "C" fn(host: *mut c_void, on: bool),
    /// What the player's keyboard layout prints on a key (an `ACKEE_KEY_*`, which names the
    /// key's place on a US keyboard): `Z` for `ACKEE_KEY_W` on an AZERTY keyboard, for a prompt.
    /// Writes up to `capacity` bytes of UTF-8 to `out` and returns the full length; 0 for a key
    /// that is not one.
    pub input_key_label: unsafe extern "C" fn(
        host: *mut c_void,
        key: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Draws a line in world space this frame only, in linear RGBA, hidden behind the scene or
    /// drawn over it (`on_top`). Drawn with the physics debug lines; a packaged game whose
    /// settings say `[debug] lines = false` draws none. Refused in a parallel tick.
    pub debug_line: unsafe extern "C" fn(
        host: *mut c_void,
        from: *const AckeeVec3,
        to: *const AckeeVec3,
        color: *const AckeeColor,
        on_top: bool,
    ),

    // ----- ABI 1.23 -------------------------------------------------------------------------
    /// Pauses (true) or unpauses the game's clock from the next frame on (ABI 1.23): `dt` is
    /// zero, no fixed ticks run, and physics, animators, particles, weather, wind, hair and
    /// cloth hold still. `on_tick` still runs, for the pause menu, with
    /// [`AckeeApi::time_real_delta`] for its own animation. `ACKEE_ERROR` in a network session,
    /// whose clock belongs to every peer, and in a parallel tick.
    pub time_set_paused: unsafe extern "C" fn(host: *mut c_void, paused: bool) -> AckeeStatus,
    /// Runs the game's clock at `scale` times real time from the next frame on: 0.5 is slow
    /// motion at half speed. The fixed step runs as many ticks as the scaled time holds, each its
    /// usual length. `ACKEE_ERROR` for a scale that is not finite or not in [0, 100], in a
    /// network session and in a parallel tick; the scale is then unchanged.
    pub time_set_scale: unsafe extern "C" fn(host: *mut c_void, scale: f32) -> AckeeStatus,
    /// The real duration of the frame in seconds, whatever the pause and the scale say: what a
    /// menu animates by while `dt` is zero.
    pub time_real_delta: unsafe extern "C" fn(host: *mut c_void) -> f32,
    /// Whether the game's clock is paused.
    pub time_paused: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// The game clock's scale: 1 is real time.
    pub time_scale: unsafe extern "C" fn(host: *mut c_void) -> f32,
    /// Starts preloading an asset (UTF-8 path relative to the asset directory) on the I/O
    /// workers: a prefab with the models, textures, materials and characters it names, or one
    /// model or texture file. What it decodes goes into the asset cache, so a later spawn of it
    /// loads nothing. A spawn of something still preloading waits for it, so what a frame holds
    /// never depends on how fast the disk was. Kept until a scene that preloaded it is replaced.
    /// It starts at the end of the frame; a file that is not there or does not decode shows as
    /// [`ACKEE_ASSET_FAILED`]. `ACKEE_ERROR` for a path that is not UTF-8 or is empty, and in a
    /// parallel tick; asking again for an asset already asked for does nothing.
    pub asset_preload:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> AckeeStatus,
    /// How far a preload got (`ACKEE_ASSET_*`), for a loading screen. [`ACKEE_ASSET_NONE`] for
    /// an asset nothing preloaded.
    pub asset_state:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> u32,

    // ----- ABI 1.24 -------------------------------------------------------------------------
    /// Turns foot features on or off (ABI 1.24): any of [`ACKEE_FOOT_LOCK`],
    /// [`ACKEE_FOOT_TOE_ROLL`] and [`ACKEE_FOOT_STRIDE_WARP`] in `features`, for the foot on the
    /// leg `foot` names (`left_leg`), or for every foot when `length` is zero. The rest of each
    /// setting stays as the rig file has it; all three act while foot placement is on.
    ///
    /// Fails, changing nothing, for an entity with no rig, a foot the rig has not got, bits it
    /// does not know, and toe roll on a named foot without toes; for every foot, toe roll goes to
    /// the feet that have toes and fails only where none has.
    pub foot_features_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        foot: *const c_char,
        length: usize,
        features: u32,
        enabled: bool,
    ) -> AckeeStatus,
    /// What the foot on the leg `foot` names is doing: whether it is pinned and where, how far
    /// it rolled onto its ball, its stride ratio, and which features are on. Fails for an entity
    /// with no rig, a foot the rig has not got, and a null `out`.
    pub foot_state: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        foot: *const c_char,
        length: usize,
        out: *mut AckeeFootState,
    ) -> AckeeStatus,

    // ----- ABI 1.25 -------------------------------------------------------------------------
    /// Binds the function `function` of the script component `component` (qualified,
    /// `module.Type`, or a short name only one module uses) on `listener` to the event `event`
    /// that a component of `source` emits (ABI 1.25). Each time `source` emits it, the function
    /// is called with the event's arguments at the start of the next update, after the
    /// listeners on `source` itself; the bindings of one event are called in the order they
    /// were made. Binding the same function to the same event again does nothing. A binding
    /// ends when either entity is despawned.
    ///
    /// Takes effect when the callback returns. Fails, binding nothing, when the listener has
    /// no such component, the component no such function, no component of `source` declares
    /// the event, or the function's parameters are not the event's.
    pub event_bind: unsafe extern "C" fn(
        host: *mut c_void,
        source: AckeeEntity,
        event: AckeeStr,
        listener: AckeeEntity,
        component: AckeeStr,
        function: AckeeStr,
    ) -> AckeeStatus,
    /// Ends a binding [`AckeeApi::event_bind`] made, when the callback returns. Unbinding what
    /// isn't bound does nothing.
    pub event_unbind: unsafe extern "C" fn(
        host: *mut c_void,
        source: AckeeEntity,
        event: AckeeStr,
        listener: AckeeEntity,
        component: AckeeStr,
        function: AckeeStr,
    ) -> AckeeStatus,
    /// Whether `entity` has the script component `component`.
    pub component_has:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, component: AckeeStr) -> bool,
    /// Adds the script component `component` to `entity` when the callback returns; it begins
    /// play on the next update. Fails for a type no module has, an entity already holding it,
    /// and in a parallel tick.
    pub component_add: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        component: AckeeStr,
    ) -> AckeeStatus,
    /// Removes the script component `component` from `entity` when the callback returns,
    /// after its `on_end_play`; its bindings end. Fails for an entity without it, and in a
    /// parallel tick.
    pub component_remove: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        component: AckeeStr,
    ) -> AckeeStatus,
    /// The entities holding the script component `component`, oldest first: up to `capacity`
    /// of them written to `out`, and how many there are returned, so a caller with too small a
    /// buffer can ask again. 0 for a type no module has.
    pub entities_with_component: unsafe extern "C" fn(
        host: *mut c_void,
        component: AckeeStr,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,

    // ----- ABI 1.26 -------------------------------------------------------------------------
    /// Sets a bus's volume (`ACKEE_BUS_*`; 1 is as mixed, 0 silent) at the end of the frame,
    /// and keeps it in the player's settings, so it is set again at the next start (ABI 1.26).
    pub audio_bus_volume_set:
        unsafe extern "C" fn(host: *mut c_void, bus: u32, volume: f32) -> AckeeStatus,
    /// A bus's volume as last set (this frame included), from the player's settings; 1 until
    /// it is set, and for an unknown bus.
    pub audio_bus_volume_get: unsafe extern "C" fn(host: *mut c_void, bus: u32) -> f32,
    /// The entities with solid colliders on the layers in `mask` that a sphere overlaps now: no
    /// sensor and no step needed. Each entity once, in entity order (as a sensor of the shape
    /// reports after a step); sensors are left out. Up to `capacity` written to `out`, and how
    /// many there are returned.
    pub overlap_sphere: unsafe extern "C" fn(
        host: *mut c_void,
        center: *const AckeeVec3,
        radius: f32,
        mask: u32,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// [`AckeeApi::overlap_sphere`] for a box of `half_extents`, turned by `rotation`.
    pub overlap_box: unsafe extern "C" fn(
        host: *mut c_void,
        center: *const AckeeVec3,
        half_extents: *const AckeeVec3,
        rotation: *const AckeeQuat,
        mask: u32,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// [`AckeeApi::overlap_sphere`] for a capsule along its local Y, `half_height` from its
    /// centre to each end's centre, turned by `rotation`.
    pub overlap_capsule: unsafe extern "C" fn(
        host: *mut c_void,
        center: *const AckeeVec3,
        half_height: f32,
        radius: f32,
        rotation: *const AckeeQuat,
        mask: u32,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// Makes a character's capsule `half_height` tall, keeping its feet where they are: a
    /// crouch, and standing up. Growing is refused (false, nothing changes) when the taller
    /// capsule would overlap something solid; false too for an entity without a character
    /// controller and a capsule collider.
    pub character_resize:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, half_height: f32) -> bool,

    // ----- ABI 1.27 -------------------------------------------------------------------------
    /// A bus's number by name (ABI 1.27): `ACKEE_BUS_*` for the fixed four, and one of the
    /// project's own (`[[audio.bus]]`) for the others, for every call that takes a bus; -1 for a
    /// name that is no bus. `name` is UTF-8, pointer and length.
    pub audio_bus_find:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> i32,
    /// Sends a bus's filters towards a low-pass at `low_pass` Hz and a high-pass at `high_pass`
    /// Hz over `seconds` (20000 and above, and 0, are off), at the end of the frame. A
    /// snapshot playing applies on top.
    pub audio_bus_filter_set: unsafe extern "C" fn(
        host: *mut c_void,
        bus: u32,
        low_pass: f32,
        high_pass: f32,
        seconds: f32,
    ) -> AckeeStatus,
    /// Sends one of the project's snapshots (`[audio.snapshots.<name>]`) towards `weight`
    /// (0 out, 1 all the way in) over `seconds`; an error for a name the project has none of.
    pub audio_snapshot_blend: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        weight: f32,
        seconds: f32,
    ) -> AckeeStatus,
    /// Sends a loop's or a positional sound's own filters towards `low_pass` and `high_pass`
    /// over `seconds`, as [`AckeeApi::audio_bus_filter_set`] does a bus's. Occlusion's
    /// low-pass goes on top.
    pub sound_filter_set: unsafe extern "C" fn(
        host: *mut c_void,
        handle: u32,
        low_pass: f32,
        high_pass: f32,
        seconds: f32,
    ) -> AckeeStatus,
    /// Plays a voice of the sound container at `path` (a `*.sound.ron` asset, relative to the
    /// asset directory) at `volume` times what it chooses, and returns its handle, stopped
    /// like a loop's with [`AckeeApi::sound_stop`]; 0 for a path that is not UTF-8. A
    /// container that does not load plays nothing (and says so in the log).
    pub sound_container_play: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        volume: f32,
    ) -> u32,
    /// [`AckeeApi::sound_container_play`] at a point, heard as the container's `spatial` says.
    pub sound_container_play_at: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        position: *const AckeeVec3,
        volume: f32,
    ) -> u32,
    /// Plays the `*.music.ron` track at `path` on `quantize` (`ACKEE_QUANTIZE_*`) of the one
    /// playing, fading that one out over `fade` seconds from there; at once with none playing.
    pub music_play: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        quantize: u32,
        fade: f32,
    ) -> AckeeStatus,
    /// Plays a one-shot on `quantize` of the music, on the music's bus.
    pub music_stinger: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        quantize: u32,
        volume: f32,
    ) -> AckeeStatus,
    /// Sends the music's intensity towards `value` (0 to 1) over `seconds`: stems fade in and
    /// out across their ranges as it moves.
    pub music_intensity_set: unsafe extern "C" fn(host: *mut c_void, value: f32, seconds: f32),
    /// Fades the music out over `fade` seconds from `quantize` of what is playing.
    pub music_stop: unsafe extern "C" fn(host: *mut c_void, quantize: u32, fade: f32),

    // ----- ABI 1.28 -------------------------------------------------------------------------
    /// Plays the `*.sequence.ron` at `path` (relative to the asset directory) from its start on
    /// the next fixed tick (ABI 1.28), returning its handle; 0 for a sequence that does not
    /// load (the log says why).
    pub sequence_play:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> u32,
    /// Stops a sequence, leaving what its `stop` setting says. Whether it was playing.
    pub sequence_stop: unsafe extern "C" fn(host: *mut c_void, handle: u32) -> bool,
    /// Seconds into a playing sequence; negative once it has stopped, or for a handle that
    /// never played.
    pub sequence_time: unsafe extern "C" fn(host: *mut c_void, handle: u32) -> f32,
    /// Plays a montage into the slot `slot` of the entity's animation graph, from `section`
    /// (empty for its start), returning its id; 0 for an entity with no graph or a montage that
    /// does not load. `montage` is a `*.montage.ron` path relative to the asset directory, or a
    /// clip's name, played with the default blends. A montage already in the slot is
    /// interrupted.
    pub montage_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        slot: *const c_char,
        slot_length: usize,
        montage: *const c_char,
        montage_length: usize,
        section: *const c_char,
        section_length: usize,
    ) -> u32,
    /// Eases the montage in a slot out over `seconds`. Whether one was playing.
    pub montage_stop: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        slot: *const c_char,
        slot_length: usize,
        seconds: f32,
    ) -> bool,
    /// Jumps the montage in a slot to one of its sections. Whether it could.
    pub montage_jump: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        slot: *const c_char,
        slot_length: usize,
        section: *const c_char,
        section_length: usize,
    ) -> bool,
    /// Where a montage is: `ACKEE_MONTAGE_*`.
    pub montage_state: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, id: u32) -> u32,
    /// Plays the property clip at `path` (`*.propclip.ron`) on the entity from its start,
    /// replacing any it plays.
    pub property_clip_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Stops the entity's property clip where it is. Whether it was playing.
    pub property_clip_stop: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,

    // ----- ABI 1.29 -------------------------------------------------------------------------
    /// Adds the scene at `path` (relative to the asset directory) to the world beside the one
    /// playing (ABI 1.29), returning its handle; its entities arrive at the end of the frame,
    /// their ids in a namespace of the scene's own. 0 for an empty path, a world that holds as
    /// many added scenes as it can, and on a networked client, whose scenes are the server's. A file that is missing or does not parse is found out at
    /// the end of the frame: the log says why and the handle reads as `ACKEE_SCENE_NONE`.
    pub scene_add:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> u32,
    /// Takes an added scene's entities out of the world at the end of the frame, through the
    /// same cleanup as any despawn. Whether it was added; false on a networked client.
    pub scene_remove: unsafe extern "C" fn(host: *mut c_void, handle: u32) -> bool,
    /// Where an added scene is: `ACKEE_SCENE_*`.
    pub scene_added_state: unsafe extern "C" fn(host: *mut c_void, handle: u32) -> u32,
    /// Changes the scene to the one at `path` once it has preloaded, the scene playing now
    /// running on (and drawing its loading screen) until then; then it is an ordinary
    /// `scene_load`. Fails, and asks for nothing, for an empty path, while a change is in
    /// progress, and on a networked client.
    pub scene_change:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> AckeeStatus,
    /// How far the scene change in progress got, 0 to 1, never going back; negative when no
    /// change is in progress.
    pub scene_change_progress: unsafe extern "C" fn(host: *mut c_void) -> f32,

    // ----- ABI 1.30 -------------------------------------------------------------------------
    // Platform services (Phase 44b): the store the game was started from, or none. What
    // gameplay unlocks, sets and submits is recorded by the engine whatever the store said, and
    // written into the game report, so a replay on any backend checks it.
    /// Unlocks an achievement (ABI 1.30). Whether this run had not unlocked it before.
    pub achievement_unlock:
        unsafe extern "C" fn(host: *mut c_void, id: *const c_char, length: usize) -> bool,
    /// Whether an achievement is unlocked, in this run or by the store's account.
    pub achievement_unlocked:
        unsafe extern "C" fn(host: *mut c_void, id: *const c_char, length: usize) -> bool,
    /// Sets a stat. False for a value that is not finite.
    pub stat_set: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        value: f64,
    ) -> bool,
    /// Reads a stat into `out`: as this run set it, or as the store has it. False when neither
    /// has it.
    pub stat_get: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        out: *mut f64,
    ) -> bool,
    /// Submits a score to a leaderboard; the store keeps the player's best.
    pub leaderboard_submit:
        unsafe extern "C" fn(host: *mut c_void, board: *const c_char, length: usize, score: i64),
    /// Sets what the player's friends see they are doing (`status`, or the store's own keys);
    /// an empty value clears the key.
    pub presence_set: unsafe extern "C" fn(
        host: *mut c_void,
        key: *const c_char,
        key_length: usize,
        value: *const c_char,
        value_length: usize,
    ),
    /// Whether the store's overlay is over the game.
    pub overlay_active: unsafe extern "C" fn(host: *mut c_void) -> bool,
    // Lobbies and the relay (Phase 44c).
    /// Creates a lobby with the player in it; its id, 0 without lobbies.
    pub lobby_create:
        unsafe extern "C" fn(host: *mut c_void, max_members: u32, is_public: bool) -> u64,
    /// Joins a lobby (found, or the one an invite named). Whether it could.
    pub lobby_join: unsafe extern "C" fn(host: *mut c_void, id: u64) -> bool,
    /// Leaves the lobby the player is in.
    pub lobby_leave: unsafe extern "C" fn(host: *mut c_void),
    /// Opens the store's page for inviting friends to the lobby. Whether there is one.
    pub lobby_invite: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// The lobby an invite the player accepted from outside the game names, once; 0 for none.
    pub lobby_take_invite: unsafe extern "C" fn(host: *mut c_void) -> u64,
    /// Hosts a listen server over the store's relay for the lobby this player owns, at the end
    /// of the frame.
    pub net_host_relay: unsafe extern "C" fn(host: *mut c_void) -> AckeeStatus,
    /// Joins the lobby's host over the store's relay.
    pub net_join_relay: unsafe extern "C" fn(host: *mut c_void) -> AckeeStatus,
    // Tests (Phase 44d): what a test component (`AckeeModuleExt::tests`) reports.
    /// Fails the test running now, with a message; the first failure is the one reported, with
    /// its frame. Outside a test, logs it as an error.
    pub test_fail: unsafe extern "C" fn(host: *mut c_void, message: *const c_char, length: usize),
    /// Ends the test running now as passed, at the end of the frame.
    pub test_pass: unsafe extern "C" fn(host: *mut c_void),

    // ----- ABI 1.31 -------------------------------------------------------------------------
    // Blackboards (Phase 45b): an agent's typed keys, which behaviour trees, perception and
    // every language read and write the same tick. A read of a key the entity's blackboard
    // lacks, or holds as another type, answers false and leaves `out` alone; such a write is
    // refused (false).
    /// Reads a bool key (ABI 1.31).
    pub blackboard_get_bool: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        out: *mut bool,
    ) -> bool,
    /// Reads an int key.
    pub blackboard_get_int: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        out: *mut i32,
    ) -> bool,
    /// Reads a float key.
    pub blackboard_get_float: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        out: *mut f32,
    ) -> bool,
    /// Reads a vector key.
    pub blackboard_get_vector: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        out: *mut AckeeVec3,
    ) -> bool,
    /// Reads an entity key; the null entity when it holds none.
    pub blackboard_get_entity: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        out: *mut AckeeEntity,
    ) -> bool,
    /// Reads a name key: writes up to `capacity` bytes of its UTF-8 text to `out` (which may
    /// be null to ask only for the length) and its full length to `written`.
    pub blackboard_get_name: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        out: *mut c_char,
        capacity: usize,
        written: *mut usize,
    ) -> bool,
    /// Writes a bool key.
    pub blackboard_set_bool: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        value: bool,
    ) -> bool,
    /// Writes an int key.
    pub blackboard_set_int: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        value: i32,
    ) -> bool,
    /// Writes a float key.
    pub blackboard_set_float: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        value: f32,
    ) -> bool,
    /// Writes a vector key.
    pub blackboard_set_vector: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        value: *const AckeeVec3,
    ) -> bool,
    /// Writes an entity key; the null entity clears it.
    pub blackboard_set_entity: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        value: AckeeEntity,
    ) -> bool,
    /// Writes a name key.
    pub blackboard_set_name: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
        value: *const c_char,
        value_length: usize,
    ) -> bool,
    /// Puts a key back to its type's zero. Whether the blackboard has it.
    pub blackboard_clear: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
    ) -> bool,
    /// Whether a key holds something other than its type's zero: what a tree's observers ask.
    pub blackboard_is_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        key: *const c_char,
        length: usize,
    ) -> bool,
    // Behaviour trees (Phase 45a). Only the machine with authority ticks them.
    /// Gives the entity a `*.behaviour.ron` tree (relative to the asset directory) to run from
    /// the next fixed step, replacing any it had. Whether the entity is alive.
    pub behaviour_start: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> bool,
    /// Starts or stops the entity's tree; stopping aborts what runs on the next fixed step.
    /// Whether it has one.
    pub behaviour_set_running:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, running: bool) -> bool,
    /// Whether the entity's tree is running.
    pub behaviour_running: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// The external task the entity's tree waits on, the first in node order: writes up to
    /// `capacity` bytes of its name to `out` (which may be null) and returns the full length,
    /// 0 when it waits on none.
    pub behaviour_task: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Finishes the running external task `name`; the tree sees it end on its next step.
    /// Whether one by that name was running.
    pub behaviour_finish_task: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        succeeded: bool,
    ) -> bool,
    // Perception (Phase 45c).
    /// Makes a noise agents hear within `loudness` metres (scaled by their sensitivity), from
    /// `instigator` (the null entity for no one), at the next fixed step.
    pub perception_noise: unsafe extern "C" fn(
        host: *mut c_void,
        position: *const AckeeVec3,
        loudness: f32,
        instigator: AckeeEntity,
    ),
    /// Tells `victim`'s perception it was hurt by `instigator` (or the null entity).
    pub perception_damage: unsafe extern "C" fn(
        host: *mut c_void,
        victim: AckeeEntity,
        instigator: AckeeEntity,
        amount: f32,
    ),
    /// The entity the agent is most aware of; the null entity for none.
    pub perception_target:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> AckeeEntity,
    /// How the agent last sensed `source`: `ACKEE_SENSE_*`.
    pub perception_sense:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, source: AckeeEntity) -> u32,
    /// Forgets everything the agent remembers. Whether it perceives at all.
    pub perception_forget: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    // Environment queries (Phase 45d).
    /// Runs the `*.query.ron` at `path` for the entity: writes up to `capacity` of the points
    /// that survived its filters to `out`, best first, and their full number to `count`.
    /// False when the query does not load.
    pub env_query: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
        out: *mut AckeeQueryItem,
        capacity: u32,
        count: *mut u32,
    ) -> bool,

    // ----- ABI 1.32 -------------------------------------------------------------------------
    // Vehicles (Phase 46): a chassis with a `vehicle` section, solved in the physics step.
    /// Sets what the vehicle is asked to do from the next physics step on (ABI 1.32). Whether
    /// the entity is a vehicle.
    pub vehicle_set_input: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        input: *const AckeeVehicleInput,
    ) -> bool,
    /// The vehicle as its last physics step left it. Whether the entity is a vehicle.
    pub vehicle_state: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeVehicleState,
    ) -> bool,
    /// One of its wheels. False for an entity that is not a vehicle and a wheel it lacks.
    pub vehicle_wheel: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        wheel: u32,
        out: *mut AckeeVehicleWheel,
    ) -> bool,

    // ----- ABI 1.33 -------------------------------------------------------------------------
    // The sky (Phase 50): an image or a `*.sky.ron` under the asset directory, swapped or
    // blended to at the end of the frame. A null path (or length 0) is no sky.
    /// Swaps the sky at once (ABI 1.33). Whether the request was taken.
    pub sky_set:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> bool,
    /// Crossfades to another sky over `seconds` (at once for 0).
    pub sky_blend: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        seconds: f32,
    ) -> bool,
    /// Turns the sky and its lighting around +Y, in degrees.
    pub sky_rotation: unsafe extern "C" fn(host: *mut c_void, degrees: f32),
    /// Scales the sky and its lighting by stops over the scene's `sky_intensity`.
    pub sky_exposure: unsafe extern "C" fn(host: *mut c_void, ev: f32),

    // ----- ABI 1.34 -------------------------------------------------------------------------
    // Procedural terrain (Phase 51): the biome map, and the scatter layers the game grows
    // around it at runtime instead of storing.
    /// The biome under a world point (ABI 1.34): its index in the terrain's biome list, or -1
    /// where no terrain with a biome map is under it. Its name (UTF-8, not terminated) goes to
    /// `name`, up to `capacity` bytes; `length` receives its whole length.
    pub terrain_biome_at: unsafe extern "C" fn(
        host: *mut c_void,
        x: f32,
        z: f32,
        name: *mut c_char,
        capacity: usize,
        length: *mut usize,
    ) -> i32,
    /// The points a runtime scatter layer named `layer` places within `radius` metres of
    /// `center` (across the ground), nearest first: up to `capacity` written to `out`. Returns
    /// how many there are in all. The same for a seed every run, wherever the player stands.
    pub terrain_scatter_near: unsafe extern "C" fn(
        host: *mut c_void,
        layer: *const c_char,
        length: usize,
        center: AckeeVec3,
        radius: f32,
        out: *mut AckeeScatterPoint,
        capacity: u32,
    ) -> u32,

    // ----- ABI 1.35 -------------------------------------------------------------------------
    // Water (Phase 52): the surface gameplay floats and swims on, computed on the CPU from
    // position, time and seed, the same on every machine.
    /// The water's surface height over a world point, waves included (ABI 1.35). False where
    /// there is no water.
    pub water_height_at:
        unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32, out: *mut f32) -> bool,
    /// How deep the water is over a world point: its surface above the ground under it.
    pub water_depth_at:
        unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32, out: *mut f32) -> bool,
    /// The water's velocity at its surface over a world point: a river's flow and the waves'
    /// orbit.
    pub water_flow_at:
        unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32, out: *mut AckeeVec3) -> bool,
    /// Changes a floating body's water density and drags. False for an entity that does not
    /// float.
    pub buoyancy_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        density: f32,
        linear_drag: f32,
        angular_drag: f32,
    ) -> bool,
    /// Whether an entity is in the water: a swimmer swimming, a floating body touching it, or
    /// its origin under the surface.
    pub in_water: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,

    // ----- ABI 1.36 -------------------------------------------------------------------------
    // The weather over the world (Phase 53): volumes, storms, forecasts, the climate and the
    // seasons, all on the fixed step and the same on every machine.
    /// The weather at a world point (ABI 1.36): the global weather with the volumes, the storms
    /// and the climate there. False without weather.
    pub weather_at: unsafe extern "C" fn(
        host: *mut c_void,
        at: AckeeVec3,
        out: *mut AckeeWeatherSample,
    ) -> bool,
    /// Starts a storm cell centred at world `(x, z)`, returning its id; 0 without weather or
    /// on a machine without authority over it.
    pub weather_storm_spawn:
        unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32, cell: *const AckeeStormCell) -> u64,
    /// The storms in the sky: up to `capacity` written to `out`, oldest first. Returns how many
    /// there are in all.
    pub weather_storms:
        unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeStorm, capacity: u32) -> u32,
    /// Plays a `*.forecast.ron` (UTF-8, not terminated) from the clock's hour; an empty path
    /// stops the one playing. False if it does not load, or without authority.
    pub weather_forecast_set:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> bool,
    /// The season the date and the latitude make. False without weather.
    pub season_get: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeSeason) -> bool,

    // ----- ABI 1.37 -------------------------------------------------------------------------
    // Gameplay frameworks (Phase 54). Every name, path and query is UTF-8 and not terminated.
    /// Gives an entity a gameplay tag (`Status.Burning`). True if it was new.
    pub tag_add: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        tag: *const c_char,
        length: usize,
    ) -> bool,
    /// Takes a tag of the entity's own away. True if it had it.
    pub tag_remove: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        tag: *const c_char,
        length: usize,
    ) -> bool,
    /// Whether the entity carries the tag or one under it (`Status` matches
    /// `Status.Burning`), its own or one its effects grant.
    pub tag_has: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        tag: *const c_char,
        length: usize,
    ) -> bool,
    /// An attribute's value now, with every modifier on it in the fixed order: base, plus the
    /// adds, times the multiplies, unless an override applies. False if the entity has no such
    /// attribute.
    pub attribute_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        out: *mut f32,
    ) -> bool,
    /// An attribute's base, before modifiers.
    pub attribute_base: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        out: *mut f32,
    ) -> bool,
    /// Sets an attribute's base, within its bounds.
    pub attribute_set_base: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        value: f32,
    ) -> bool,
    /// Applies the `*.effect.ron` at `path` to an entity, returning its id (0 if the entity has
    /// no attributes or the effect does not load). `predicted` marks a client's guess, which
    /// [`AckeeApi::effect_settle`] keeps or rolls back.
    pub effect_apply: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
        predicted: bool,
    ) -> u64,
    /// Takes an effect away, and its modifiers.
    pub effect_remove:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, id: u64) -> bool,
    /// The server's word on a predicted effect: kept, or taken away with what it did to bases
    /// undone.
    pub effect_settle: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        id: u64,
        accepted: bool,
    ) -> bool,
    /// One cell of the `*.table.ron` at `path`, by row key and column. False (and a kind of
    /// `ACKEE_CELL_NONE`) if there is none.
    pub table_get: unsafe extern "C" fn(
        host: *mut c_void,
        cell: *const AckeeTableRef,
        out: *mut AckeeTableCell,
    ) -> bool,
    /// A text cell's text: up to `capacity` bytes written to `out`, not terminated. Returns
    /// its whole length in bytes (0 for a cell that is not text).
    pub table_text: unsafe extern "C" fn(
        host: *mut c_void,
        cell: *const AckeeTableRef,
        out: *mut c_char,
        capacity: u32,
    ) -> u32,
    /// How many rows the table at `path` has (0 if it does not load).
    pub table_rows:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> u32,
    /// The key of the table's row `index`: up to `capacity` bytes written to `out`. Returns
    /// the key's whole length (0 past the last row).
    pub table_row_key: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        index: u32,
        out: *mut c_char,
        capacity: u32,
    ) -> u32,
    /// The free smart-object slots within `radius` of `near` whose tags (with their object's)
    /// match `query` (tags separated by commas; `?` before one of several, `!` before one that
    /// must be absent), nearest first: up to `capacity` written to `out`. Returns how many
    /// there are in all.
    pub smart_object_find: unsafe extern "C" fn(
        host: *mut c_void,
        query: *const c_char,
        length: usize,
        near: AckeeVec3,
        radius: f32,
        out: *mut AckeeSmartSlot,
        capacity: u32,
    ) -> u32,
    /// Claims a slot for `user`. False if someone else has it.
    pub smart_object_claim: unsafe extern "C" fn(
        host: *mut c_void,
        object: AckeeEntity,
        slot: u32,
        user: AckeeEntity,
    ) -> bool,
    /// Lets a slot go, if `user` has it.
    pub smart_object_release: unsafe extern "C" fn(
        host: *mut c_void,
        object: AckeeEntity,
        slot: u32,
        user: AckeeEntity,
    ) -> bool,
    /// Makes an input context active (again, at the top of its priority). False if the input
    /// map has no such context.
    pub input_context_push:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> bool,
    /// Makes an input context inactive. False if it was not active.
    pub input_context_pop:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> bool,
    /// A context's two-axis input after its modifiers; zero when no active context has it.
    pub input_vector:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> AckeeVec2,
    /// Rebinds an action to whatever key, mouse button or pad button was pressed this frame,
    /// the player's own binding from then on, saved for their next run. `context` empty for the
    /// map's own actions. False if nothing was pressed.
    pub input_rebind: unsafe extern "C" fn(
        host: *mut c_void,
        context: *const c_char,
        context_length: usize,
        action: *const c_char,
        action_length: usize,
    ) -> bool,
    /// Puts an action back to the input map's bindings. False if it had not been changed.
    pub input_rebind_reset: unsafe extern "C" fn(
        host: *mut c_void,
        context: *const c_char,
        context_length: usize,
        action: *const c_char,
        action_length: usize,
    ) -> bool,

    // ----- ABI 1.38 -------------------------------------------------------------------------
    // A floating origin (Phase 55). Positions everywhere else stay `f32`, relative to the
    // origin; these say where the origin is.
    /// Where the world's origin is, absolute metres, and how many times it has moved. Always
    /// answers (an origin that never moved is zero, epoch 0); true when the scene has a
    /// floating origin or it has moved.
    pub world_origin_get:
        unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeWorldOrigin) -> bool,
    /// Moves the world, at the end of the frame, so its origin is at this absolute position
    /// (rounded to whole 4 m): before a teleport across a large world. False in networked
    /// play, where the origin stays still.
    pub world_origin_rebase:
        unsafe extern "C" fn(host: *mut c_void, x: f64, y: f64, z: f64) -> bool,

    // ----- ABI 1.39 -------------------------------------------------------------------------
    // 2D (Phase 58): bodies in the plane, rays, characters, tiles, skeletons and lights.
    /// A 2D body's velocity: `x` and `y` in metres a second and `z` its turn in radians a
    /// second, counter-clockwise. False when the entity has no 2D body.
    pub body2d_velocity:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, out: *mut AckeeVec3) -> bool,
    /// Sets a 2D body's velocity, as [`AckeeApi::body2d_velocity`] reads it.
    pub body2d_set_velocity: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        velocity: *const AckeeVec3,
    ) -> bool,
    /// Pushes a 2D body by an impulse in newton-seconds, through its centre.
    pub body2d_impulse:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, x: f32, y: f32) -> bool,
    /// The first 2D collider a ray in the plane hits within `max_distance`, skipping
    /// `exclude`'s body; `z` of the point and normal is 0. A tilemap's outline answers with
    /// the tilemap's entity.
    pub raycast_2d: unsafe extern "C" fn(
        host: *mut c_void,
        origin_x: f32,
        origin_y: f32,
        direction_x: f32,
        direction_y: f32,
        max_distance: f32,
        exclude: AckeeEntity,
        out: *mut AckeeRayHit,
    ) -> bool,
    /// Moves a 2D character by this many metres against the world, sliding along what it
    /// meets: [`ACKEE_MOVE2D_MOVED`] and [`ACKEE_MOVE2D_GROUNDED`] as they apply, 0 when the
    /// entity is not a 2D character.
    pub character2d_move:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, x: f32, y: f32) -> u32,
    /// The tile at a cell of a layer of the entity's tilemap, or [`ACKEE_NO_TILE`].
    pub tile_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        layer: *const c_char,
        layer_length: usize,
        x: i32,
        y: i32,
    ) -> u32,
    /// Sets a cell; [`ACKEE_NO_TILE`] empties it and lets its terrain neighbours choose
    /// their tiles again. The map's drawing, chains and occluders follow.
    pub tile_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        layer: *const c_char,
        layer_length: usize,
        x: i32,
        y: i32,
        tile: u32,
    ) -> bool,
    /// Paints a cell with a terrain of the map's tile set, which retiles it and its
    /// neighbours by the terrain's rule.
    pub tile_paint_terrain: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        layer: *const c_char,
        layer_length: usize,
        terrain: *const c_char,
        terrain_length: usize,
        x: i32,
        y: i32,
    ) -> bool,
    /// Plays a clip of the entity's 2D skeleton from its start.
    pub skeleton2d_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        clip: *const c_char,
        clip_length: usize,
    ) -> bool,
    /// Sets a 2D light's colour (linear RGB), intensity and radius.
    pub light2d_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        color: *const AckeeVec3,
        intensity: f32,
        radius: f32,
    ) -> bool,

    // ----- ABI 1.40 -------------------------------------------------------------------------
    // UI and accessibility (Phase 59): the new draws, rich text, strings in the run's
    // locale, captions, and canvases in the world.
    /// A rectangle with corners rounded to `radius` UI units.
    pub ui_rounded_rect: unsafe extern "C" fn(
        host: *mut c_void,
        rect: *const AckeeRect,
        radius: f32,
        color: *const AckeeColor,
    ),
    /// A rectangle's outline `width` thick, inside its edge, corners rounded to `radius`.
    pub ui_border: unsafe extern "C" fn(
        host: *mut c_void,
        rect: *const AckeeRect,
        width: f32,
        radius: f32,
        color: *const AckeeColor,
    ),
    /// A rectangle filled from `from` to `to` along `angle` (radians; 0 left to right).
    pub ui_linear_gradient: unsafe extern "C" fn(
        host: *mut c_void,
        rect: *const AckeeRect,
        angle: f32,
        from: *const AckeeColor,
        to: *const AckeeColor,
    ),
    /// The ellipse in a rectangle, `inner` at its centre and `outer` at its edge.
    pub ui_radial_gradient: unsafe extern "C" fn(
        host: *mut c_void,
        rect: *const AckeeRect,
        inner: *const AckeeColor,
        outer: *const AckeeColor,
    ),
    /// An image as a nine-slice: `slice` its borders as fractions of the image (left, top,
    /// right, bottom in `x`, `y`, `width`, `height`), drawn `borders` UI units wide.
    pub ui_nine_slice: unsafe extern "C" fn(
        host: *mut c_void,
        rect: *const AckeeRect,
        path: *const c_char,
        path_length: usize,
        slice: *const AckeeRect,
        borders: *const AckeeRect,
        color: *const AckeeColor,
    ),
    /// A quad turned `rotation` radians clockwise about its centre: solid, or with a `path`
    /// (length 0 for none) showing its `uv` rectangle.
    pub ui_quad: unsafe extern "C" fn(
        host: *mut c_void,
        center: *const AckeeVec2,
        size: *const AckeeVec2,
        rotation: f32,
        color: *const AckeeColor,
        path: *const c_char,
        path_length: usize,
        uv: *const AckeeRect,
    ),
    /// Text with inline spans (`[color=#rrggbb]`, `[b]`, `[size=N]`, `[img=path]`,
    /// `[icon=Action]`); `font` and `bold_font` are `ui_font` ids, 0 the default.
    pub ui_rich_text: unsafe extern "C" fn(
        host: *mut c_void,
        position: *const AckeeVec2,
        size: f32,
        color: *const AckeeColor,
        align: u32,
        font: u32,
        bold_font: u32,
        text: *const c_char,
        length: usize,
    ),
    /// A string in the run's locale, filled from `arg_count` name and value pairs in `args`
    /// (`args[2i]` the name, `args[2i + 1]` the value; a plural entry reads `count`). Writes
    /// up to `capacity` bytes and returns the full length; a missing key answers with itself.
    pub text_get: unsafe extern "C" fn(
        host: *mut c_void,
        key: *const c_char,
        key_length: usize,
        args: *const AckeeStr,
        arg_count: usize,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// The run's locale (`pt-BR`), written as `text_get` writes.
    pub locale_get:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,
    /// Shows a caption for `seconds`: `text` a string key or the line; `speaker` may be empty.
    pub caption_show: unsafe extern "C" fn(
        host: *mut c_void,
        speaker: *const c_char,
        speaker_length: usize,
        text: *const c_char,
        text_length: usize,
        seconds: f32,
    ) -> bool,
    /// Sends the `ui_*` draws that follow to the entity's world canvas, or back to the screen
    /// with the null entity. False when the entity has no world canvas. The screen again at
    /// the end of every callback.
    pub ui_world_target: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Where the mouse's ray from the active camera meets the entity's world canvas, in its UI
    /// units. False when it doesn't.
    pub ui_world_hit:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, out: *mut AckeeVec2) -> bool,

    // ----- ABI 1.41 -------------------------------------------------------------------------
    // Local players and the pads' extras (Phase 60): players 1 to 4 joining with a device, each
    // with their own actions, bindings and rumble; a pad's motion, adaptive triggers and haptics
    // where it has them; and whether the game runs on a Steam Deck. Player numbers are 0 to 3.
    /// Lets devices nobody has join by pressing a join button (South or Start on a pad, Enter
    /// on the keyboard), or stops them.
    pub players_set_joining: unsafe extern "C" fn(host: *mut c_void, on: bool),
    /// How many local players have joined.
    pub player_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// A player's device. False for a player there isn't.
    pub player_info:
        unsafe extern "C" fn(host: *mut c_void, player: u32, out: *mut AckeePlayerInfo) -> bool,
    /// Removes a player; those after them move down one.
    pub player_remove: unsafe extern "C" fn(host: *mut c_void, player: u32) -> bool,
    /// What happened to the players this frame, up to `capacity`; returns how many there were.
    pub player_events:
        unsafe extern "C" fn(host: *mut c_void, out: *mut AckeePlayerEvent, capacity: u32) -> u32,
    /// Is the action held on the player's device, as their map and contexts say?
    pub player_action_down: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        action: *const c_char,
        length: usize,
    ) -> bool,
    /// Was it pressed this frame?
    pub player_action_pressed: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        action: *const c_char,
        length: usize,
    ) -> bool,
    /// An axis on the player's device, -1 to 1.
    pub player_axis: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        axis: *const c_char,
        length: usize,
    ) -> f32,
    /// A context's two-axis input on the player's device.
    pub player_vector: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        name: *const c_char,
        length: usize,
        out: *mut AckeeVec2,
    ) -> bool,
    /// Pushes or pops one of the player's own input contexts.
    pub player_context_push: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        context: *const c_char,
        length: usize,
    ) -> bool,
    pub player_context_pop: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        context: *const c_char,
        length: usize,
    ) -> bool,
    /// Rebinds an action of the player's (`context` empty for the map's own) to what their
    /// device pressed this frame, kept in their own bindings file.
    pub player_rebind: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        context: *const c_char,
        context_length: usize,
        action: *const c_char,
        action_length: usize,
    ) -> bool,
    /// Rumbles the player's pad. False for a keyboard player or a lost pad.
    pub player_rumble: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        strong: f32,
        weak: f32,
        seconds: f32,
    ) -> bool,
    /// What a pad has beyond buttons, sticks and rumble (`ACKEE_PAD_CAP_*`); `pad` as the
    /// pad calls take it (0 the player's pad, 1 to 8 a slot).
    pub pad_capabilities: unsafe extern "C" fn(host: *mut c_void, pad: u32) -> u32,
    /// A pad's motion sensors this frame. False for a pad without them.
    pub pad_motion:
        unsafe extern "C" fn(host: *mut c_void, pad: u32, out: *mut AckeePadMotion) -> bool,
    /// Sets how a pad's left (`right` false) or right trigger pushes back. False, and nothing
    /// changed, for a pad without adaptive triggers.
    pub pad_trigger_effect: unsafe extern "C" fn(
        host: *mut c_void,
        pad: u32,
        right: bool,
        effect: *const AckeeTriggerEffect,
    ) -> bool,
    /// A short haptic pulse. False, and nothing done, for a pad without HD haptics.
    pub pad_haptic: unsafe extern "C" fn(
        host: *mut c_void,
        pad: u32,
        right: bool,
        strength: f32,
        seconds: f32,
    ) -> bool,
    /// Whether the game runs on a Steam Deck.
    pub steam_deck: unsafe extern "C" fn(host: *mut c_void) -> bool,

    // ----- ABI 1.42 -------------------------------------------------------------------------
    // Staying connected (Phase 61): voice chat in networked play, and what happened to the
    // connections this frame (clients dropping and rejoining, a host that left). Players are
    // named by client id, the listen server's own player by `ACKEE_NET_SERVER`.
    /// When this machine's microphone sends (`ACKEE_TALK_*`). False for a mode there isn't.
    pub voice_set_mode: unsafe extern "C" fn(host: *mut c_void, mode: u32) -> bool,
    /// Holds or lets go of push-to-talk.
    pub voice_set_push_to_talk: unsafe extern "C" fn(host: *mut c_void, held: bool),
    /// Mutes this machine's microphone: nothing is sent.
    pub voice_set_muted: unsafe extern "C" fn(host: *mut c_void, muted: bool),
    /// Mutes or unmutes another player here: the server stops sending their voice.
    pub voice_mute_player: unsafe extern "C" fn(host: *mut c_void, client: u32, muted: bool),
    /// Another player's volume here, 0 to 2.
    pub voice_set_volume: unsafe extern "C" fn(host: *mut c_void, client: u32, volume: f32),
    /// Proximity voice: players are heard only within `metres` of their character, fading
    /// with distance. 0 or less: everyone everywhere, at full volume. On a server it decides
    /// who is sent a voice; on a client, how loud it is.
    pub voice_set_range: unsafe extern "C" fn(host: *mut c_void, metres: f32),
    /// Whether a player was heard in the last quarter of a second.
    pub voice_talking: unsafe extern "C" fn(host: *mut c_void, client: u32) -> bool,
    /// Whether this machine's microphone is sending.
    pub voice_sending: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// What happened to the connections this frame, up to `capacity`; returns how many there
    /// were.
    pub net_connection_events: unsafe extern "C" fn(
        host: *mut c_void,
        out: *mut AckeeConnectionEvent,
        capacity: u32,
    ) -> u32,
    /// On a client: whether it lost the server and is trying to get back, to it or to the
    /// client taking over from a host that left.
    pub net_reconnecting: unsafe extern "C" fn(host: *mut c_void) -> bool,

    // ----- ABI 1.43 -------------------------------------------------------------------------
    // Destruction and soft bodies (Phase 62): blows that break destructibles, their state, and
    // pushes and stiffness for soft bodies. A destructible is named by any of its entities: the
    // original, a piece or a body broken off it. A networked client's blows break nothing: the
    // server decides, and its breaks reach the clients.
    /// Damages every destructible within `radius` metres of `point` by up to `amount`, less
    /// with distance (an explosion). Returns how many connections broke.
    pub destruction_damage_at:
        unsafe extern "C" fn(host: *mut c_void, point: AckeeVec3, radius: f32, amount: f32) -> u32,
    /// The same, for one destructible.
    pub destructible_damage: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        point: AckeeVec3,
        radius: f32,
        amount: f32,
    ) -> u32,
    /// Breaks every connection still holding. Returns how many broke.
    pub destructible_shatter: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// How broken a destructible is. False for an entity that is not one.
    pub destructible_state: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeDestructibleState,
    ) -> bool,
    /// The hash of its pieces and connections, to the bit: the same seed gives the same on
    /// every machine. 0 for an entity that is not one.
    pub destructible_hash: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u64,
    /// Pushes a soft body: the particles within `radius` of `point` share `impulse`
    /// (newton-seconds). False for an entity that is not one.
    pub soft_body_impulse: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        point: AckeeVec3,
        radius: f32,
        impulse: AckeeVec3,
    ) -> bool,
    /// A soft body's volume now over its volume at rest; -1 for an entity that is not one.
    pub soft_body_volume: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> f32,
    /// How much a soft body's edges and volume give (XPBD compliance; 0 is rigid).
    pub soft_body_set_compliance: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        edge: f32,
        volume: f32,
    ) -> bool,

    // ----- ABI 1.44 -------------------------------------------------------------------------
    // Rendering extras (Phase 63): the members of a crowd drawn from vertex animation textures,
    // and the parameters of the game's own post effects. A member plays on by the fixed step;
    // a post effect is named by its file's stem and its parameters by the names its
    // `*.post.ron` gives them.
    /// How many members a crowd has; 0 for an entity that is not one.
    pub vat_member_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// A member of a crowd. False for an entity that is not one, or a member past the end.
    pub vat_member: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        member: u32,
        out: *mut AckeeVatMember,
    ) -> bool,
    /// Replaces a member. False for an entity that is not a crowd, a member past the end or a
    /// clip it does not have.
    pub vat_set_member: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        member: u32,
        value: *const AckeeVatMember,
    ) -> bool,
    /// Adds a member; its index, or [`ACKEE_NO_MEMBER`].
    pub vat_add_member: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeVatMember,
    ) -> u32,
    /// Plays a clip by name on a member, from `time` seconds at `speed` times its rate.
    pub vat_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        member: u32,
        clip: *const c_char,
        clip_length: usize,
        time: f32,
        speed: f32,
    ) -> bool,
    /// Sets a post effect's parameter from the next frame on. False where there is no such
    /// effect or parameter.
    pub post_effect_set: unsafe extern "C" fn(
        host: *mut c_void,
        effect: *const c_char,
        effect_length: usize,
        parameter: *const c_char,
        parameter_length: usize,
        x: f32,
        y: f32,
        z: f32,
        w: f32,
    ) -> bool,
    /// Reads a post effect's parameter into `out` (four floats).
    pub post_effect_get: unsafe extern "C" fn(
        host: *mut c_void,
        effect: *const c_char,
        effect_length: usize,
        parameter: *const c_char,
        parameter_length: usize,
        out: *mut f32,
    ) -> bool,
    /// Turns a post effect on or off. False where there is no such effect.
    pub post_effect_enable: unsafe extern "C" fn(
        host: *mut c_void,
        effect: *const c_char,
        effect_length: usize,
        enabled: bool,
    ) -> bool,

    // ----- ABI 1.45 -------------------------------------------------------------------------
    // Synths (Phase 64): `*.synth.ron` graphs played on the audio thread. A synth is named by
    // the handle its play call returned; its parameters and triggers by the names its graph
    // gives them. What gameplay does to one reaches it at the start of its next block, and is
    // in the run's report.
    /// Starts a synth heard everywhere at once. Its handle, or 0 for a graph that does not
    /// build.
    pub synth_play: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        path_length: usize,
        volume: f32,
    ) -> u32,
    /// Starts a synth heard from a point in the world.
    pub synth_play_at: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        path_length: usize,
        position: *const AckeeVec3,
        volume: f32,
    ) -> u32,
    /// Sets a parameter by name. False for a synth or parameter that is not there.
    pub synth_set: unsafe extern "C" fn(
        host: *mut c_void,
        synth: u32,
        parameter: *const c_char,
        parameter_length: usize,
        value: f32,
    ) -> bool,
    /// A parameter as gameplay last set it (its default before that).
    pub synth_get: unsafe extern "C" fn(
        host: *mut c_void,
        synth: u32,
        parameter: *const c_char,
        parameter_length: usize,
        out: *mut f32,
    ) -> bool,
    /// Fires a trigger by name.
    pub synth_trigger: unsafe extern "C" fn(
        host: *mut c_void,
        synth: u32,
        trigger: *const c_char,
        trigger_length: usize,
    ) -> bool,
    /// Moves where a synth is heard from.
    pub synth_set_position:
        unsafe extern "C" fn(host: *mut c_void, synth: u32, position: *const AckeeVec3) -> bool,
    /// Fades a synth out over `seconds` and ends it.
    pub synth_stop: unsafe extern "C" fn(host: *mut c_void, synth: u32, seconds: f32) -> bool,
    /// Whether a synth is playing: started and not stopped.
    pub synth_playing: unsafe extern "C" fn(host: *mut c_void, synth: u32) -> bool,

    // ----- ABI 1.46 -------------------------------------------------------------------------
    // Full-body IK (Phase 65): a humanoid's whole body reaching for targets, solved on the fixed
    // tick after the animation graph and after the rig's limb targets, look-ats and feet, so an
    // effector's joint ends where it says. The effectors are `hips`, `head`, `left_hand`,
    // `right_hand`, `left_foot` and `right_foot`; their positions and rotations are in world
    // space and converted into the character's space every fixed tick, so a character walking
    // past a handle keeps reaching for the handle.
    /// Pulls an effector towards a world-space position, and towards a world-space rotation
    /// when `rotation` is not null (null keeps the joint's rotation). `weight` is how much of
    /// the way there it goes; zero releases it. False for an entity whose skeleton is not a
    /// humanoid with a rig, an effector that is not one of the six, and a null `position`.
    pub fbik_set_effector: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        effector: *const c_char,
        effector_length: usize,
        position: *const AckeeVec3,
        rotation: *const AckeeQuat,
        weight: f32,
    ) -> bool,
    /// Holds an effector's joint where the animation puts it, by `weight`, while the rest of the
    /// body reaches.
    pub fbik_pin_effector: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        effector: *const c_char,
        effector_length: usize,
        weight: f32,
    ) -> bool,
    /// Releases an effector, so the animation alone decides where its joint is again.
    pub fbik_clear_effector: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        effector: *const c_char,
        effector_length: usize,
    ) -> bool,
    /// How stiff a joint is, 0 to 1, and how far it may turn from the animation, in degrees
    /// (180 is no limit). False for a joint the solver does not know.
    pub fbik_set_joint: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        joint: *const c_char,
        joint_length: usize,
        stiffness: f32,
        max_degrees: f32,
    ) -> bool,
    /// How much of the gap a hand cannot reach the body closes by moving the hips
    /// (`body_pull`) and by leaning the spine (`lean`), each 0 to 1.
    pub fbik_set_body: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        body_pull: f32,
        lean: f32,
    ) -> bool,
    /// How far an effector ended from its target at the last solve, in metres. False when it
    /// has not been solved.
    pub fbik_effector_error: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        effector: *const c_char,
        effector_length: usize,
        out: *mut f32,
    ) -> bool,

    // ----- ABI 1.47 -------------------------------------------------------------------------
    // Reactivity (Phase 66): components that bring the components they need, and observers
    // called when a component is added, changed or removed, or an event is triggered on an
    // entity. Components are named as gameplay names them elsewhere: a module's component
    // `module.Type` (or a short name only one module uses), or an engine component by its name
    // (`Transform`, `PointLight`). An observer is a function of a script component taking one
    // entity, the one the trigger happened to; the host calls it at the start of its next
    // update or fixed update after the trigger, in the order the triggers happened and, for
    // one trigger, in the order the observers were added. Added, changed and event triggers are
    // seen at the end of the stage they happen in, and removals at once, but every call waits
    // for that next update: by the time a removal's observer runs, the component, or the whole
    // entity if it was despawned, is gone. A changed observer is not called for its own writes.
    /// From now on, whenever `component` is added to an entity that lacks `required`, a
    /// `required` with its defaults is added too, at once, before anything else sees the
    /// entity. False for a name the host does not know, an engine component it cannot add with
    /// its defaults as `required`, and a component requiring itself.
    pub component_require: unsafe extern "C" fn(
        host: *mut c_void,
        component: *const c_char,
        component_length: usize,
        required: *const c_char,
        required_length: usize,
    ) -> bool,
    /// Calls the function `function` of the script component `component` on `observer` with
    /// the entity a trigger happened to, each time it happens: `kind` is one of the
    /// `ACKEE_OBSERVE_*` constants and `subject` the component (added, changed, removed) or the
    /// event (event) it watches. Returns the observer's id, or 0 when refused: a dead
    /// `observer` or one without the component, a function that does not take one entity, an
    /// unknown kind, or an unknown or empty subject. The observer ends with
    /// [`AckeeApi::observer_remove`], or when its entity is despawned.
    pub observer_add: unsafe extern "C" fn(
        host: *mut c_void,
        observer: AckeeEntity,
        component: *const c_char,
        component_length: usize,
        function: *const c_char,
        function_length: usize,
        kind: u32,
        subject: *const c_char,
        subject_length: usize,
    ) -> u32,
    /// Ends an observer; calls it has already queued are dropped. False for an id that is not
    /// an observer.
    pub observer_remove: unsafe extern "C" fn(host: *mut c_void, id: u32) -> bool,
    /// Triggers the event `event` on `entity`, for the event observers of that name at the end
    /// of the stage. False for a dead entity or an empty name.
    pub event_trigger: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        event: *const c_char,
        event_length: usize,
    ) -> bool,

    // ----- ABI 1.48 -------------------------------------------------------------------------
    // Crowd agents (Phase 67): the agents of a crowd that walks (a VAT crowd whose scene
    // section has a `walk`), each with a goal it steers to around the others and the blocked
    // ground. Positions and goals are relative to the crowd's entity and on its ground
    // plane: a call ignores the y it is given and answers with y 0. An agent is named by its
    // id, which is its own until it is removed; a freed id is reused, lowest first, by the next
    // agent added. A removed agent's member stays standing where it was.
    /// How many agents a walking crowd has; 0 for an entity that is not one.
    pub crowd_agent_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// How many of a walking crowd's agents have arrived at their goals; 0 for an entity that
    /// is not one.
    pub crowd_arrived_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// Adds an agent at `position` walking to `goal`, drawn as a new member; its id, or
    /// [`ACKEE_NO_CROWD_AGENT`] for an entity that is not a walking crowd.
    pub crowd_agent_add: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        position: *const AckeeVec3,
        goal: *const AckeeVec3,
    ) -> u32,
    /// Removes an agent. False for an entity that is not a walking crowd, or an id that is not
    /// one of its agents.
    pub crowd_agent_remove:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, agent: u32) -> bool,
    /// Gives an agent a new goal; it walks again even if it had arrived. False for an entity
    /// that is not a walking crowd, or an id that is not one of its agents.
    pub crowd_agent_set_goal: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        agent: u32,
        goal: *const AckeeVec3,
    ) -> bool,
    /// An agent of a walking crowd. False for an entity that is not one, or an id that is not
    /// one of its agents.
    pub crowd_agent: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        agent: u32,
        out: *mut AckeeCrowdAgent,
    ) -> bool,

    // ----- ABI 1.49 -------------------------------------------------------------------------
    // What the phases since 1.44 left for a call (the follow-ups of Phases 40a, 41, 44, 50,
    // 51g, 53, 54, 59, 61 and 67c), and, in the component extension table, the components a
    // component requires (Phase 66a, `AckeeComponentExt::requirements`).
    /// Switches host migration for the relay sessions joined from now on (`[net]
    /// host_migration`), and for the running relay client session where it can come back
    /// (joined with a rejoin grace). The setting is kept either way; returns whether a running
    /// session took it.
    pub net_set_host_migration: unsafe extern "C" fn(host: *mut c_void, on: bool) -> bool,
    /// Whether host migration is on for relay sessions.
    pub net_host_migration: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// Why the store's services (Steam, or any other) are off, for a game's menu to show:
    /// written as `text_get` writes, the full length returned; 0 when they are on.
    pub platform_services_reason:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,
    /// Deletes a save slot, its backup and its copy in the store's cloud storage, at once.
    /// Whether there was anything to delete; false for an empty name.
    pub save_delete:
        unsafe extern "C" fn(host: *mut c_void, slot: *const c_char, slot_length: usize) -> bool,
    /// How much of the scene's sky image is shown under the computed sky, 0 to 1 (the scene's
    /// `image_sky_weight`, which render volumes may still override), at the end of the frame.
    pub sky_image_weight: unsafe extern "C" fn(host: *mut c_void, weight: f32),
    /// The night over the computed sky, at the end of the frame: the Milky Way's brightness
    /// (0 to 4, 0 for none) and whether the moon is drawn lit by its phase rather than as a
    /// flat disc. Nothing for a scene without a computed sky.
    pub sky_night_set: unsafe extern "C" fn(host: *mut c_void, milky_way: f32, moon_phase: bool),
    /// Eases one band of a bus's equaliser (`ACKEE_EQ_LOW_SHELF`, `_PEAK`, `_HIGH_SHELF`) to
    /// a frequency (20 to 20,000 Hz), a gain (-24 to 24 dB) and a Q (0.1 to 10) over `time`
    /// seconds, at the end of the frame; the bus's filters stay as they are.
    /// [`ACKEE_ERROR`] for a bus or band there isn't and a value that is not finite.
    pub audio_bus_eq_set: unsafe extern "C" fn(
        host: *mut c_void,
        bus_index: u32,
        band: u32,
        freq_hz: f32,
        gain_db: f32,
        q: f32,
        time: f32,
    ) -> AckeeStatus,
    /// The same for a looping sound or a container's voice, by its handle, under whatever
    /// occlusion does to it. [`ACKEE_ERROR`] for handle 0 too.
    pub sound_eq_set: unsafe extern "C" fn(
        host: *mut c_void,
        sound: u32,
        band: u32,
        freq_hz: f32,
        gain_db: f32,
        q: f32,
        time: f32,
    ) -> AckeeStatus,
    /// Lets the weather's drops run down the camera's lens, or stops them (they are on until
    /// this says otherwise, where the scene's sky events ask for them).
    pub weather_lens_drops_set: unsafe extern "C" fn(host: *mut c_void, enabled: bool),
    /// Whether the lens drops are on.
    pub weather_lens_drops_get: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// An action's bindings as the player has them (their own, or the input map's), in a
    /// context or, for an empty context, the map's own actions; up to `capacity` of them
    /// written to `out`. Returns how many there are: 0 for an action there isn't.
    pub input_bindings_get: unsafe extern "C" fn(
        host: *mut c_void,
        context: *const c_char,
        context_length: usize,
        action: *const c_char,
        action_length: usize,
        out: *mut AckeeBinding,
        capacity: u32,
    ) -> u32,
    /// Gives an action the player's own bindings, every one of `count`, kept with their other
    /// bindings beside the settings (no bindings unbinds it). False for an empty action and a
    /// binding there isn't (an unknown kind or code, a threshold not between 0 and 1).
    pub input_bindings_set: unsafe extern "C" fn(
        host: *mut c_void,
        context: *const c_char,
        context_length: usize,
        action: *const c_char,
        action_length: usize,
        bindings: *const AckeeBinding,
        count: u32,
    ) -> bool,
    /// Tells a screen reader about a widget drawn this frame: its role (`ACKEE_ROLE_*`), the
    /// label it reads, and whether it has the focus. The widget kits call it for every widget.
    pub ui_accessible: unsafe extern "C" fn(
        host: *mut c_void,
        role: u32,
        label: *const c_char,
        label_length: usize,
        focused: bool,
    ),
    /// Whether an entity's world canvas is hidden by what is in front of it (true) or drawn
    /// over the scene. False for an entity without one.
    pub ui_world_canvas_depth_test:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, depth_test: bool) -> bool,
    /// A crowd's distance bands: where its members start moving on every second and every
    /// fourth baked frame, and past which nobody is drawn (0 for never). False for an entity
    /// that is not a crowd, and bands that are not finite or not in order.
    pub crowd_bands_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        bands: *const AckeeCrowdBands,
    ) -> bool,
    /// A crowd's distance bands; a crowd whose scene gave none answers `FLT_MAX` for the near
    /// and mid distances (every member plays every frame at any distance). False for an entity
    /// that is not a crowd.
    pub crowd_bands_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeCrowdBands,
    ) -> bool,
    /// Draws an entity's model as an octahedral impostor past a distance, baked from the
    /// model when the renderer next can; one it had is replaced. False for a dead entity and
    /// an impostor whose numbers are not finite or whose frames or resolution are 0.
    pub impostor_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        impostor: *const AckeeImpostor,
    ) -> bool,
    /// Draws an entity's model whole again at every distance. False when it had no impostor.
    pub impostor_clear: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// How many particles an entity's emitter and its sub-emitters have alive; 0 for an entity
    /// without one.
    pub particle_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// A hash of an entity's particles (each one's id, age, place and velocity, and whether it
    /// stuck), as the game report hashes an emitter's; for comparing two runs. 0 for an entity
    /// without an emitter.
    pub particle_state_hash: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u64,

    // ----- ABI 1.50 -------------------------------------------------------------------------
    // DLC (Phase 44f): what the player owns of the game's DLC, the store's page for one, and
    // one bought while the game runs. `ACKEE_FAKE_DLC=<id>,<id>` makes `dlc_owned` true for
    // those app ids on any backend and `store_open` succeed without a store. The DLC asked
    // about and the pages opened are written into the game report.
    /// Whether the player owns DLC `app_id` and has it installed. False without a store.
    pub dlc_owned: unsafe extern "C" fn(host: *mut c_void, app_id: u32) -> bool,
    /// Opens the store's overlay on DLC `app_id`'s page, put in the cart when `add_to_cart`.
    /// False when it could not (no store, or the overlay is off).
    pub store_open: unsafe extern "C" fn(host: *mut c_void, app_id: u32, add_to_cart: bool) -> bool,
    /// A DLC that finished installing since the last call, one at a time; 0 for none.
    pub dlc_take_installed: unsafe extern "C" fn(host: *mut c_void) -> u32,
    // ----- ABI 1.51 -------------------------------------------------------------------------
    // The calls Phases 68g-91 recorded while the ABI was held at 1.50 (ADR 0125), grouped by
    // area. Each area has an `ACKEE_*_MINOR` of 51 for modules to check.

    // 2D (Phases 58d and 58c, ADR 0093): what a 2D skeleton's clip passed this frame, and a
    // 2D light's shape. `ACKEE_TWO_D_EXTRAS_MINOR`.
    /// How many events the entity's 2D skeleton's clip passed in its last step, in order
    /// (footsteps, sounds); 0 for an entity without a 2D skeleton or a clip.
    pub skeleton2d_event_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// Event `index` of those: its name copied into `name` (up to `name_length` bytes, no
    /// terminator) and what it is, `ACKEE_SKELETON_EVENT_*`, into `kind` (either may be null).
    /// Returns the name's whole length in bytes, or -1 for an index past the count.
    pub skeleton2d_event: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        index: u32,
        name: *mut c_char,
        name_length: u32,
        kind: *mut i32,
    ) -> i32,
    /// Shapes a 2D light: `height` world units above the plane, which normal-mapped sprites are
    /// shaded from; `softness` world units its shadows' edges soften over at its radius; and
    /// `penetration` world units it reaches into the occluders it falls on, so the faces of
    /// walls toward it are lit. False for an entity without a 2D light, and values that are
    /// not finite or are negative.
    pub light2d_set_shape: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        height: f32,
        softness: f32,
        penetration: f32,
    ) -> bool,

    // Weather surfaces and the weather an entity feels (Phases 53f and 54a, ADRs 0090 and
    // 0091): deep snow and mud where gameplay asks, and the weather through the volumes an
    // entity's gameplay tags match. `ACKEE_WEATHER_SURFACES_MINOR`.
    /// How hard the deep snow at a world point holds back something wading through it, 0 to 1:
    /// what gameplay scales a character's or a vehicle's speed by (the engine slows nothing
    /// on its own). 0 without deep snow, and for a point that is not finite.
    pub weather_deep_snow_resistance:
        unsafe extern "C" fn(host: *mut c_void, position: AckeeVec3) -> f32,
    /// The deep snow's surface above the ground at a world point, metres: the plain snow
    /// cover where there is no deep snow, 0 without the surface simulation.
    pub weather_deep_snow_depth:
        unsafe extern "C" fn(host: *mut c_void, position: AckeeVec3) -> f32,
    /// The mud's rut at a world point, 0 (none) to 1: 0 without mud.
    pub weather_mud: unsafe extern "C" fn(host: *mut c_void, position: AckeeVec3) -> f32,
    /// The weather an entity feels where it stands: the global weather with the volumes, the
    /// storms and the climate there, through the volumes its gameplay tags (its own and those
    /// its effects grant) match. False without weather, and for an entity that is not placed.
    pub weather_for: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeWeatherSample,
    ) -> bool,

    // The far field (Phase 77, ADR 0116): data layers switched from gameplay, and the
    // streaming grid's cells. Positions are the world's, relative to a moved origin as every
    // other position is; the host makes them absolute for the grid. `ACKEE_FAR_FIELD_MINOR`.
    /// Switches a data layer on or off: its entities come into the world or leave it at the
    /// end of this frame, in the order the switches were asked for (`data_layer_get` answers
    /// with the switch at once). False for a layer the scene does not declare, and on a
    /// networked client (the server's switch reaches clients on the same tick by itself).
    pub data_layer_set: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr, on: bool) -> bool,
    /// Whether a data layer is on: 1 on, 0 off, -1 for a layer the scene does not declare.
    pub data_layer_get: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr) -> i32,
    /// The streaming grid's state for the cell of `layer` under a world point, as
    /// `ACKEE_GRID_CELL_*`: `ACKEE_GRID_CELL_NONE` without a grid or where the partition has
    /// no such cell.
    pub grid_cell_state:
        unsafe extern "C" fn(host: *mut c_void, layer: AckeeStr, position: AckeeVec3) -> i32,
    /// Whether every grid layer's cells around a world point are in the world: what a spawn or
    /// a teleport there waits for. True where there is no grid.
    pub grid_ready_at: unsafe extern "C" fn(host: *mut c_void, position: AckeeVec3) -> bool,
    /// Whether the grid is holding the game's clock this frame (a due cell is still loading):
    /// for a loading indicator.
    pub grid_hold_clock: unsafe extern "C" fn(host: *mut c_void) -> bool,

    // Materials (Phase 74c, ADR 0117): a graph material's parameters set on one entity, over
    // its instance's values, as a block of its own. The values are simulation state (they
    // replicate with the entity and so record into network replays) and are kept with or
    // without a renderer. `ACKEE_ENTITY_MATERIALS_MINOR`.
    /// Sets a scalar or vector parameter (four floats; a scalar reads `value[0]`) of the graph
    /// materials `entity` is drawn with, over its instance's values: the entity is drawn with a
    /// block of its own from the next frame. A name its graphs do not have is kept and has no
    /// effect. `ACKEE_ERROR` for a dead entity, an empty name and a value that is not finite.
    pub material_entity_parameter_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        value: *const f32,
    ) -> AckeeStatus,
    /// Reads a parameter back into `value` (four floats): the entity's own value, else its
    /// first graph material's (the instance's, else the graph's default). `ACKEE_ERROR` where
    /// it has neither (always, for a parameter it has not set, without a renderer).
    pub material_entity_parameter_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        value: *mut f32,
    ) -> AckeeStatus,
    /// Drops the entity's own values: it is drawn with its instance's again from the next
    /// frame. `ACKEE_ERROR` for a dead entity.
    pub material_entity_parameters_clear:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> AckeeStatus,

    // Effects (Phases 76d and 76f, ADR 0121): gameplay writing to an effect's data channel,
    // and what the channel did. `ACKEE_FX_CHANNELS_MINOR`.
    /// Writes an event to the data channel `channel` (an impact, a footstep): it is drained
    /// into the channel's pool at the end of the frame, culled by distance from the camera and
    /// held to the channel's budget, each event a burst along its normal. In order; refused in
    /// a parallel tick. False when no loaded effect declares the channel, for a null event or
    /// a `struct_size` below 1.51's, and for a position or normal that is not finite.
    pub fx_channel_write: unsafe extern "C" fn(
        host: *mut c_void,
        channel: AckeeStr,
        event: *const AckeeChannelEvent,
    ) -> bool,
    /// What a data channel has done since it was made, into `out` (five counts, or null):
    /// events written, taken, culled for distance and dropped for the budget, and particles
    /// burst. False when no loaded effect declares the channel.
    pub fx_channel_stats:
        unsafe extern "C" fn(host: *mut c_void, channel: AckeeStr, out: *mut u64) -> bool,

    // Text (Phases 70c, 70d and 70f, ADR 0104): what a text field needs of the platform, styled
    // text and the running game's language. `ACKEE_TEXT_EXTRAS_MINOR`.
    /// What the IME is composing and has not committed, as UTF-8: writes up to `capacity`
    /// bytes to `out` (not NUL-terminated) and returns the full length, 0 while nothing is
    /// being composed. `caret` (or null) gets the IME's caret in bytes into that text: the
    /// text's length where the IME hides it. Recorded and replayed with the rest of the input.
    pub input_composition: unsafe extern "C" fn(
        host: *mut c_void,
        out: *mut c_char,
        capacity: usize,
        caret: *mut u32,
    ) -> u32,
    /// Where the focused text field's caret is, in UI units: the IME puts its candidate window
    /// beside it while the IME is on ([`AckeeApi::input_text_capture`]). Null, or a rectangle
    /// that is not finite, for none: the platform places it. Applied at the end of the frame;
    /// refused in a parallel tick.
    pub input_ime_area: unsafe extern "C" fn(host: *mut c_void, rect: *const AckeeRect),
    /// The clipboard's text as UTF-8, written as [`AckeeApi::input_text`] writes: the system's
    /// in a windowed game, the text last set by [`AckeeApi::clipboard_set`] where the system
    /// has none (a headless run, a server). 0 for an empty clipboard. Not recorded with the
    /// input; refused in a parallel tick.
    pub clipboard_get:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,
    /// Copies UTF-8 text to the clipboard (the system's too in a windowed game). Refused in a
    /// parallel tick and for text that is not UTF-8.
    pub clipboard_set: unsafe extern "C" fn(host: *mut c_void, text: *const c_char, length: usize),
    /// Draws text as [`AckeeApi::ui_text_box`] does, with a style: the distance-field atlas,
    /// letter spacing and line height in UI units and line heights, justification, a line
    /// limit with an ellipsis, an outline and a drop shadow. A zeroed style (its `struct_size`
    /// set) draws exactly what `ui_text_box` draws. Nothing is drawn for a null style or one
    /// whose `struct_size` is below 1.51's.
    pub ui_text_styled: unsafe extern "C" fn(
        host: *mut c_void,
        font: u32,
        x: f32,
        y: f32,
        size: f32,
        max_width: f32,
        color: *const AckeeColor,
        align: u32,
        text: *const c_char,
        length: usize,
        style: *const AckeeTextStyle,
    ),
    /// Switches the running game's language (`pt-BR`, `ja`, or the pseudo-locale `qps-ploc`):
    /// its string tables are loaded if they were not, every [`AckeeApi::text_get`] from now on
    /// answers in it (through its language to the project's default where it has no entry),
    /// and the UI's fonts by locale follow it. False for an empty locale and without strings;
    /// refused in a parallel tick.
    pub locale_set:
        unsafe extern "C" fn(host: *mut c_void, locale: *const c_char, length: usize) -> bool,

    // Online (Phases 69b and 69c, ADR 0082): a leaderboard's rows, the store's lobby search, and
    // why a server refused this client. `ACKEE_ONLINE_EXTRAS_MINOR`.
    /// Asks the store for a range of a leaderboard's rows (`ACKEE_SCORES_*`): ranks
    /// `first_or_before` to `last_or_after` from 1 for the top, `first_or_before` rows above
    /// the player's and `last_or_after` below for around the player; the friends' ignore both.
    /// The rows arrive later ([`AckeeApi::leaderboard_count`]). False without a store, for a
    /// range there is not, a negative count or a top range that is empty; refused in a
    /// parallel tick.
    pub leaderboard_request: unsafe extern "C" fn(
        host: *mut c_void,
        board: *const c_char,
        length: usize,
        range: i32,
        first_or_before: i32,
        last_or_after: i32,
    ) -> bool,
    /// How many rows of the board were last downloaded, -1 until any arrive. Refused in a
    /// parallel tick.
    pub leaderboard_count:
        unsafe extern "C" fn(host: *mut c_void, board: *const c_char, length: usize) -> i32,
    /// Row `index` of the board's last download, best first: its rank (from 1), score and the
    /// player's name (UTF-8 up to `capacity` bytes, not NUL-terminated, its whole length into
    /// `name_length`). Each out may be null. False past the last row and before any arrive.
    pub leaderboard_entry: unsafe extern "C" fn(
        host: *mut c_void,
        board: *const c_char,
        length: usize,
        index: u32,
        rank: *mut u32,
        score: *mut i64,
        name: *mut c_char,
        capacity: usize,
        name_length: *mut usize,
    ) -> bool,
    /// Searches the store's lobbies, as a server browser does: the lobbies whose data passes
    /// every filter, with the places free, as far afield and as many as `query` says. Returns
    /// how many it found, kept for [`AckeeApi::lobby_search_result`] until the next search; -1
    /// without a store or before it answers (search again later). Refused in a parallel tick.
    pub lobby_search: unsafe extern "C" fn(host: *mut c_void, query: *const AckeeLobbyQuery) -> i32,
    /// The last search's lobby `index`: its id, and its members and limit into the outs (each
    /// may be null). 0 past the last.
    pub lobby_search_result: unsafe extern "C" fn(
        host: *mut c_void,
        index: u32,
        members: *mut u32,
        max_members: *mut u32,
    ) -> u64,
    /// The last search's lobby `index`'s data under `key`, written as
    /// [`AckeeApi::input_text`] writes; 0 for a key it has not got and past the last lobby.
    pub lobby_search_data: unsafe extern "C" fn(
        host: *mut c_void,
        index: u32,
        key: *const c_char,
        key_length: usize,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Why the server refused this client the last time it tried (another protocol, a full
    /// server, no connect token, ...), written as [`AckeeApi::input_text`] writes; 0 when it
    /// was not refused. A new connection forgets it.
    pub net_refusal:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,

    // Instruments (Phases 85b and 85c, ADR 0106): gameplay's own console variables, in the
    // process's one registry beside the engine's, and console commands. `ACKEE_INSTRUMENTS_MINOR`.
    /// Registers a console variable `name` (`category.name`, one word) of `desc`'s kind
    /// (`ACKEE_CVAR_*`), defaulting to `default_value` (text the kind reads), with a help line
    /// and, for a choice, its `|`-separated `choices`. An int or float takes `desc`'s range
    /// (`min == max` for none). Values a profile or the command line gave the name before it
    /// was registered apply now. Registering the same definition again is `ACKEE_OK` (a module
    /// reloaded); `ACKEE_ERROR` for a bad name, kind, range or default, a definition other than
    /// the one the name has, and a null `desc`. Refused in a parallel tick.
    pub cvar_register: unsafe extern "C" fn(
        host: *mut c_void,
        name: AckeeStr,
        default_value: AckeeStr,
        help: AckeeStr,
        choices: AckeeStr,
        desc: *const AckeeCvarDesc,
    ) -> AckeeStatus,
    /// A flag's value (a switch: `false` only when `off`); false for any other kind and a name
    /// nothing registered.
    pub cvar_get_bool: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr) -> bool,
    /// An int's or a float's value (a flag 1 or 0); NaN for any other kind and a name nothing
    /// registered.
    pub cvar_get_number: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr) -> f64,
    /// Any variable's value as the console shows it (`true`, `auto`, `3`, `0.5`, the text),
    /// written as [`AckeeApi::input_text`] writes; 0 for a name nothing registered.
    pub cvar_get_text: unsafe extern "C" fn(
        host: *mut c_void,
        name: AckeeStr,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Sets a variable as the console does (the highest source), from text its kind reads.
    /// `ACKEE_ERROR` for a name nothing registered, a value out of its kind or range, and a
    /// development variable in a shipping build. Gameplay is not refused cheats. Refused in a
    /// parallel tick.
    pub cvar_set:
        unsafe extern "C" fn(host: *mut c_void, name: AckeeStr, value: AckeeStr) -> AckeeStatus,
    /// Goes up whenever any console variable may have changed, from any source: read it each
    /// tick and look again only when it moved.
    pub cvar_generation: unsafe extern "C" fn(host: *mut c_void) -> u64,
    /// Registers a console command (one word, not a built-in's or a variable's name), with its
    /// arguments for help (`<item> [count]`), a help line and `ACKEE_CVAR_CHEAT` for a cheat. A
    /// command of the same name is replaced (a module reloaded). Lines typed for it wait for
    /// [`AckeeApi::console_command_next`]. Refused in a parallel tick.
    pub console_command_register: unsafe extern "C" fn(
        host: *mut c_void,
        name: AckeeStr,
        usage: AckeeStr,
        help: AckeeStr,
        flags: u32,
    ) -> AckeeStatus,
    /// The arguments of the oldest line typed for command `name` that gameplay has not taken
    /// (the words after the name, one space apart), written into `args_out` and taken; returns
    /// their length, or -1 when none waits. When they do not fit `capacity` nothing is taken
    /// or written and the length is returned: call again with room. Refused in a parallel tick.
    pub console_command_next: unsafe extern "C" fn(
        host: *mut c_void,
        name: AckeeStr,
        args_out: *mut c_char,
        capacity: usize,
    ) -> i64,
    /// Prints a line in the console (and the log). Refused in a parallel tick.
    pub console_print: unsafe extern "C" fn(host: *mut c_void, line: AckeeStr),

    // Servers (Phases 88c, 88d and 88e, ADR 0109): replication groups, dormancy, spectators,
    // network replays and anti-cheat. `ACKEE_SERVERS_MINOR`.
    /// Puts a replicated entity in replication groups (a mask of up to 64 the game names): it
    /// then goes only to clients that see one of its groups, and to its owner. 0 takes it out
    /// of every group (it goes to everyone again). False for an entity that is not live and
    /// replicated. Refused in a parallel tick.
    pub net_set_groups:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, groups: u64) -> bool,
    /// The entity's replication groups; 0 for none.
    pub net_groups: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u64,
    /// The groups a client sees (server only). False on a client or standalone, and for a
    /// client that has not joined. Refused in a parallel tick.
    pub net_set_client_groups:
        unsafe extern "C" fn(host: *mut c_void, client: u32, groups: u64) -> bool,
    /// Puts a replicated entity to sleep (`dormant`) or wakes it: the server stops reading a
    /// sleeping entity's values and clients keep what they were last sent. False for an entity
    /// that is not live and replicated. Refused in a parallel tick.
    pub net_set_dormant:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, dormant: bool) -> bool,
    /// Sends a sleeping entity's values as they are now, then sleeps again. False for an
    /// entity that is not asleep. Refused in a parallel tick.
    pub net_flush_dormancy: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Lets every entity through to a client, whatever its relevancy and groups: a spectator
    /// (server only). False on a client or standalone, and for a client that has not joined.
    /// Refused in a parallel tick.
    pub net_set_spectator: unsafe extern "C" fn(host: *mut c_void, client: u32, on: bool) -> bool,
    /// Starts recording the session this server runs, as a spectator would be sent it:
    /// `keyframe_ticks` between whole snapshots (0 for 120), keeping only the last
    /// `window_ticks` ticks (0 keeps everything; a killcam keeps a few seconds). False on a
    /// client or standalone and while recording already. Refused in a parallel tick.
    pub net_record_start:
        unsafe extern "C" fn(host: *mut c_void, keyframe_ticks: u32, window_ticks: u32) -> bool,
    /// Writes what was recorded to `path` under the game's save directory (relative, without
    /// `..`). Without a window it stops recording; with one it writes the window and goes on
    /// (save the killcam, keep recording the next). False when not recording, for a path that
    /// leaves the save directory and when the file cannot be written. Refused in a parallel
    /// tick.
    pub net_record_save:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> bool,
    /// Plays a recording from `path` under the save directory in this world, which becomes a
    /// spectating client of it from its first tick, at the end of this frame (so
    /// [`AckeeApi::net_replay_state`] answers from the next): the level the recording was made
    /// in must be loaded and the build must replicate what the recording's did (a recording of
    /// other fields is refused then, in the log). False for a file that is not a recording of
    /// this protocol, while a session runs or a replay is asked for already. Refused in a
    /// parallel tick.
    pub net_replay_start:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> bool,
    /// Moves the playing replay to `tick` (on from what it shows, or back from its start).
    /// False with no replay playing. Refused in a parallel tick.
    pub net_replay_seek: unsafe extern "C" fn(host: *mut c_void, tick: u64) -> bool,
    /// Ticks the replay plays per tick of real time: 1 is real time, 0 pauses (below 0 and not
    /// finite are 0). Refused in a parallel tick.
    pub net_replay_set_speed: unsafe extern "C" fn(host: *mut c_void, speed: f32),
    /// Ends the replay and the client session it plays through, at the end of this frame (or
    /// forgets one asked to start). Refused in a parallel tick.
    pub net_replay_stop: unsafe extern "C" fn(host: *mut c_void),
    /// Where the playing replay is, into `out` (may be null). False with no replay playing.
    pub net_replay_state:
        unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeReplayState) -> bool,
    /// What the anti-cheat service last found wrong with this machine, so a game can tell the
    /// player why it was disconnected, written as [`AckeeApi::input_text`] writes; 0 for
    /// nothing (and without a service).
    pub net_anti_cheat_violation:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,

    // State graphs (Phase 87a, ADR 0107): an entity's `*.states.ron` machine, its events and
    // the state it is in. Machines step on the fixed tick, at the behaviours, on the machine
    // with authority. `ACKEE_GAME_RULES_MINOR`.
    /// Gives an entity the state graph at `path` (relative to the asset root) and starts it,
    /// replacing any machine it ran; it loads and takes its first step on the next fixed
    /// step. False for an entity that is not alive. Refused in a parallel tick.
    pub state_machine_start: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> bool,
    /// Queues an event for the entity's machine's next step (events are heard before its
    /// conditions and timers). False for an entity without a machine. In a parallel tick, only
    /// for the callback's own entity.
    pub state_machine_send: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        event: *const c_char,
        length: usize,
    ) -> bool,
    /// The state the entity's machine is in, written as [`AckeeApi::input_text`] writes; 0 for
    /// none (no machine, or one that has not taken its first step). In a parallel tick, only
    /// for the callback's own entity.
    pub state_machine_state: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,

    // Abilities (Phase 87b, ADR 0107): `*.ability.ron` granted to an entity, activated with
    // their cost and cooldown as effects, their latent tasks and their cues. A client's
    // predicted activation is settled as the engine's own are. `ACKEE_GAME_RULES_MINOR`.
    /// Grants an entity the ability at `path` (relative to the asset root). False when it had
    /// it, for an ability that does not load and an entity that is not alive. Refused in a
    /// parallel tick.
    pub ability_grant: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> bool,
    /// Takes an ability away, ending it (cancelled) if it runs. False when it was not granted.
    /// In a parallel tick, only for the callback's own entity.
    pub ability_revoke: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> bool,
    /// Activates an entity's ability: ends what it cancels, commits (pays its cost and starts
    /// its cooldown) now unless a task commits it, fires its activation cues and runs its tasks
    /// as far as they go. `ACKEE_ABILITY_OK` and the activation's id in `out_id` (may be null),
    /// or why not (`ACKEE_ABILITY_*`). `predicted` marks a client's guess at the tick it
    /// predicts: the server's state confirms it or takes it back (no end cues, its cost,
    /// cooldown and serial undone), as with the engine's own predicted activations; a server
    /// passes false. Refused in a parallel tick (`ACKEE_ABILITY_REFUSED`).
    pub ability_activate: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
        predicted: bool,
        out_id: *mut u64,
    ) -> i32,
    /// Ends the running activation of an ability, cancelled. False when none ran. In a parallel
    /// tick, only for the callback's own entity.
    pub ability_cancel: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> bool,
    /// Whether an entity's ability is running. In a parallel tick, only for the callback's own
    /// entity.
    pub ability_active: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        path: *const c_char,
        length: usize,
    ) -> bool,
    /// Sends a gameplay event to an entity's abilities: the activations waiting for it
    /// (`WaitEvent`) go on at once. False for an entity without abilities. Refused in a
    /// parallel tick.
    pub ability_event: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        event: *const c_char,
        length: usize,
    ) -> bool,
    /// Finishes the external task `name` of the entity's running activations that are on it,
    /// as succeeded or failed (a failure ends the activation): how many were. Refused in a
    /// parallel tick (0).
    pub ability_finish_task: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        succeeded: bool,
    ) -> u32,
    /// The oldest cue the entity's abilities played that the caller has not taken: its serial
    /// and lengths into `out` (may be null), and its ability's path then its cue's name into
    /// `text`, back to back; it is taken. Returns the two texts' length together, or -1 when
    /// none waits. When they do not fit `capacity` nothing is taken or written but `out`, and
    /// the length is returned: call again with room. The engine keeps the last 256 cues of
    /// every entity together, so read them each tick. Refused in a parallel tick.
    pub ability_cue_next: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeCue,
        text: *mut c_char,
        capacity: usize,
    ) -> i64,

    // Gameplay cameras (Phase 87c, ADR 0107): rigs (`camera_rig` sections, stepped once a
    // fixed step after the physics) shown through a director that blends between them and lays
    // shakes and modifiers over the view. `ACKEE_GAME_RULES_MINOR`.
    /// Shows `rig`'s view on `camera` from now on, blending from what was shown over `seconds`
    /// (0 cuts) along `curve` (`ACKEE_CAMERA_BLEND_*`). Starts the director the other camera
    /// calls need. False for an entity without a rig, an unknown curve and a time that is not
    /// finite (below 0 is 0). Refused in a parallel tick.
    pub camera_view_target: unsafe extern "C" fn(
        host: *mut c_void,
        camera: AckeeEntity,
        rig: AckeeEntity,
        seconds: f32,
        curve: u32,
    ) -> bool,
    /// Shakes the directed camera, `scale` times as hard. False without a director, and for a
    /// shake or scale that is not finite or below 0. Refused in a parallel tick.
    pub camera_shake:
        unsafe extern "C" fn(host: *mut c_void, shake: *const AckeeShake, scale: f32) -> bool,
    /// Lays a modifier over the directed camera's view, blending in: its id, 0 without a
    /// director and for a modifier that is not finite or has a time below 0. Refused in a
    /// parallel tick.
    pub camera_modifier_add:
        unsafe extern "C" fn(host: *mut c_void, modifier: *const AckeeCameraModifier) -> u64,
    /// Blends a modifier out and takes it away. False when it was not there. Refused in a
    /// parallel tick.
    pub camera_modifier_remove: unsafe extern "C" fn(host: *mut c_void, id: u64) -> bool,
    /// Turns a rig by degrees of yaw and pitch, as its look axes would (within its pitch
    /// limits). False for an entity without a loaded rig and angles that are not finite. In a
    /// parallel tick, only for the callback's own entity.
    pub camera_rig_turn:
        unsafe extern "C" fn(host: *mut c_void, rig: AckeeEntity, yaw: f32, pitch: f32) -> bool,

    // The match and its players (Phase 87d, ADR 0107): the scene's `rules` stepped on the fixed
    // tick, pawns players possess, and named values a scene change keeps.
    // `ACKEE_GAME_RULES_MINOR`.
    /// A player joins the match, onto the smallest team: their id (from 0, never reused in a
    /// match), or `ACKEE_RULES_NO_PLAYER` without a match. Refused in a parallel tick.
    pub rules_join:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> u32,
    /// A player's state into `out` (a versioned struct: set `struct_size`), their name into
    /// `name` and their team into `team` as [`AckeeApi::input_text`] writes (the whole lengths
    /// are `out`'s `name_length` and `team_length`). False for no such player or no match.
    pub rules_player: unsafe extern "C" fn(
        host: *mut c_void,
        player: u32,
        out: *mut AckeePlayerState,
        name: *mut c_char,
        name_capacity: usize,
        team: *mut c_char,
        team_capacity: usize,
    ) -> bool,
    /// Points for a player (negative takes them away). False for no such player, no match and
    /// a match not playing. Refused in a parallel tick.
    pub rules_score: unsafe extern "C" fn(host: *mut c_void, player: u32, points: i32) -> bool,
    /// A player was killed, by player `by` or by nothing (-1): deaths, kills (none for a
    /// teammate, points only while playing) and the respawn timer count, and their pawn is let
    /// go of. False for no such player, one already dead and no match. Refused in a parallel
    /// tick.
    pub rules_killed: unsafe extern "C" fn(host: *mut c_void, victim: u32, by: i64) -> bool,
    /// The match's phase, `ACKEE_MATCH_*`.
    pub rules_phase: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// A player possesses `pawn`, letting go of any pawn they had. False for an entity that is
    /// not alive. Refused in a parallel tick.
    pub pawn_possess:
        unsafe extern "C" fn(host: *mut c_void, player: u32, pawn: AckeeEntity) -> bool,
    /// The pawn a player possesses (the first in entity order); the null entity for none.
    pub pawn_of: unsafe extern "C" fn(host: *mut c_void, player: u32) -> AckeeEntity,
    /// Keeps a named value across scene changes: `value`'s kind and member, and for
    /// `ACKEE_PERSIST_TEXT` the text beside it; `ACKEE_PERSIST_NONE` forgets the name. False
    /// for an unknown kind, a number that is not finite and (forgetting) a name not kept.
    /// Refused in a parallel tick.
    pub persist_set: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        value: *const AckeePersistValue,
        text: *const c_char,
        text_length: usize,
    ) -> bool,
    /// A value kept across scene changes into `out` (may be null), and a text's into `text` as
    /// [`AckeeApi::input_text`] writes. Returns the text's whole length (0 for the other
    /// kinds), or -1 for a name not kept.
    pub persist_get: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        length: usize,
        out: *mut AckeePersistValue,
        text: *mut c_char,
        capacity: usize,
    ) -> i64,

    // Typed records (Phase 87e, ADR 0107): a record of a `*.schema.ron` written to a save slot
    // on a worker (and to the cloud), read back migrated to the schema's version.
    // `ACKEE_GAME_RULES_MINOR`.
    /// Saves a record of the schema at `schema` (relative to the asset root) to the save slot
    /// `slot` (a plain name), on the engine's worker: every field the schema has, of its type,
    /// and no other, in any order. Each field's name, and its text for a text or a text list,
    /// are byte ranges of `text`. False for a schema that does not load, a slot that is not a
    /// plain name, a range outside `text`, and a record the schema refuses. Refused in a
    /// parallel tick.
    pub record_save: unsafe extern "C" fn(
        host: *mut c_void,
        schema: *const c_char,
        schema_length: usize,
        slot: *const c_char,
        slot_length: usize,
        fields: *const AckeeRecordField,
        count: u32,
        text: *const c_char,
        text_length: usize,
    ) -> bool,
    /// Reads the record in `slot` (falling back to its backup), migrated to the schema's
    /// version and checked: up to `capacity` fields into `out` in the schema's order, their
    /// names and texts as byte ranges of what is written into `text` (as
    /// [`AckeeApi::input_text`] writes; its whole length into `text_length`), and the version
    /// it was written at into `written_at`. Returns how many fields there are, or -1 for a
    /// schema that does not load, a missing or damaged record, one of another kind or one newer
    /// than the schema. A save still on the worker is waited for first. Refused in a parallel
    /// tick.
    pub record_load: unsafe extern "C" fn(
        host: *mut c_void,
        schema: *const c_char,
        schema_length: usize,
        slot: *const c_char,
        slot_length: usize,
        out: *mut AckeeRecordField,
        capacity: u32,
        text: *mut c_char,
        text_capacity: usize,
        text_length: *mut usize,
        written_at: *mut u32,
    ) -> i32,

    // Mix desk (Phase 83, ADR 0108): control buses, any sound on the beat, a positional sound's
    // shape, the project's attenuation curves, headphones and middleware. Each change is applied
    // at the end of the frame with the loops, in the order it was asked for, and refused in a
    // parallel tick. `ACKEE_MIX_DESK_MINOR`.
    /// Sets a value control bus (`[[audio.control]] source = "value"`) to `value` at the end of
    /// the frame: a report line with its frame. False for a name that is no value control bus
    /// and a value that is not finite. Refused in a parallel tick.
    pub audio_control_set:
        unsafe extern "C" fn(host: *mut c_void, name: AckeeStr, value: f32) -> bool,
    /// Opens (`on`) or closes an envelope control bus's gate at the end of the frame: its attack
    /// starts on that tick, or its release. A report line with its frame. False for a name that
    /// is no envelope control bus. Refused in a parallel tick.
    pub audio_control_gate:
        unsafe extern "C" fn(host: *mut c_void, name: AckeeStr, on: bool) -> bool,
    /// A control bus's value now (a set or a gate asked for this frame shows from the next);
    /// NaN for a name no control bus has.
    pub audio_control_get: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr) -> f32,
    /// Plays the sound at `path` (relative to the asset directory) once on `bus`
    /// (`ACKEE_BUS_*` or a project bus) at `volume`, starting on the music's next beat or bar
    /// (`ACKEE_QUANTIZE_*`), at once with no music: a report line with the frame it was asked
    /// on. Returns its handle, or 0 for a bus or a quantize that is none, a volume that is not
    /// finite, and in a parallel tick.
    pub sound_play_quantized: unsafe extern "C" fn(
        host: *mut c_void,
        bus: u32,
        path: AckeeStr,
        volume: f32,
        quantize: u32,
    ) -> u32,
    /// Gives the positional sound `sound` a shape (a report line) at the end of the frame: heard
    /// from the shape's nearest surface, or as a cone; [`ACKEE_SOUND_SHAPE_POINT`] makes it a
    /// point again. False for handle 0, a null `shape` or one whose `struct_size` is below
    /// 1.51's, a kind that is none, and a value that is not finite. Refused in a parallel tick.
    pub sound_shape_set:
        unsafe extern "C" fn(host: *mut c_void, sound: u32, shape: *const AckeeSoundShape) -> bool,
    /// The number of the project's attenuation curve `name` (`[[audio.attenuation]]`): a sound
    /// falls as it draws with [`AckeeSoundSpatial::rolloff`] set to
    /// [`ACKEE_ROLLOFF_CURVE_BASE`] plus it. -1 for a name no curve has.
    pub audio_curve_find: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr) -> i32,
    /// Binaural sound for headphones on or off, kept in the player's `audio.hrtf` setting (which
    /// wins over the project's `hrtf` from the next run on); positional sounds started from the
    /// end of the frame are heard through it. Not a report line: what the record works out does
    /// not change. Refused in a parallel tick.
    pub audio_hrtf_set: unsafe extern "C" fn(host: *mut c_void, on: bool),
    /// Whether sound is binaural: the player's `audio.hrtf` setting, else the project's.
    pub audio_hrtf_get: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// Posts the middleware event `event` (FMOD's `event:/...` path or Wwise's event name) at the
    /// end of the frame, on `entity`, which the engine then places as a middleware object
    /// every frame while it lives; null for no object. Returns the engine's number for it, to
    /// stop it with, or 0 without middleware (`[audio.middleware]`), for an entity that is not
    /// alive, and in a parallel tick. Nothing middleware does is in the game report.
    pub audio_middleware_post:
        unsafe extern "C" fn(host: *mut c_void, event: AckeeStr, entity: AckeeEntity) -> u32,
    /// Stops a posted middleware event, fading over `fade` seconds (0 at once), at the end of the
    /// frame. Refused in a parallel tick.
    pub audio_middleware_stop: unsafe extern "C" fn(host: *mut c_void, playing: u32, fade: f32),
    /// Sets the middleware parameter (FMOD) or RTPC (Wwise) `name` to `value` at the end of the
    /// frame, on `entity` (placed as a middleware object, as a post's is) or globally for null.
    /// Ignored for a value that is not finite and an entity that is not alive. Refused in a
    /// parallel tick.
    pub audio_middleware_parameter:
        unsafe extern "C" fn(host: *mut c_void, name: AckeeStr, value: f32, entity: AckeeEntity),

    // Splines (Phase 78b, ADR 0111): the curve of an entity's `spline` section, kept at run time
    // beside the mesh and instances the editor baked from it, for gameplay that follows a road,
    // a rail or a patrol path. Asked of in the world: the curve carried through the entity's
    // transform, distances in world metres along it. `ACKEE_SPLINES_MINOR`.
    /// The frame `distance` metres along `entity`'s spline (clamped to its ends, or wrapped round
    /// a closed one), in the world, into `out` (or null): where it is and which ways are forward,
    /// right and up there (upright, turned by the points' roll). False for an entity without a
    /// spline and a distance that is not finite.
    pub spline_sample: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        distance: f32,
        out: *mut AckeeSplineFrame,
    ) -> bool,
    /// `entity`'s spline's length in world metres, or -1 for an entity without one.
    pub spline_length: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> f32,
    /// How far along `entity`'s spline (world metres from its start) the point of it nearest
    /// `point` (in the world) is, or -1 for an entity without one and a point that is not finite.
    pub spline_nearest:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, point: AckeeVec3) -> f32,

    // Animators (Phase 80, ADR 0112): what an entity's animation graph worked out on its last
    // fixed tick (a clip's float curves, its notify states, the first motion-matching node's
    // choice), the character file's linked layers, and warping root motion onto a target.
    // `ACKEE_ANIMATORS_MINOR`. Notify states themselves need no call: they are clip events named
    // `<state>:begin`, `<state>:tick` and `<state>:end` (ABI 1.14's `animation_event`).
    /// The float curve `name`'s value as of the entity's graph's last tick (the mean of the
    /// playing clips carrying it, by the weight each shows), into `out` (or null). False for an
    /// entity with no animation graph and a curve no playing clip carries.
    pub animation_curve: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        out: *mut f32,
    ) -> bool,
    /// Whether the notify state `state` is open now: its `<state>:begin` heard on the graph's last
    /// tick or before, and its `<state>:end` not yet (so a component that starts listening inside
    /// the window knows it is in it). False for an entity with no animation graph.
    pub animation_notify_active: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        state: *const c_char,
        length: usize,
    ) -> bool,
    /// Links one of the character file's `layers` (clip substitutions; the last linked wins) from
    /// the graph's next tick. Fails for an entity with no animation graph and a layer the file has
    /// not got.
    pub animation_link_layer: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        layer: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Unlinks a linked layer from the graph's next tick. Fails for an entity with no animation
    /// graph and a layer that is not linked.
    pub animation_unlink_layer: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        layer: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Warps the entity's root motion onto `position` (in its transform's space, metres) over the
    /// next `seconds`: each fixed tick the clips' travel is turned and scaled on the ground (and
    /// its rise scaled) by what turns the travel left onto the way left to the target, so the
    /// entity arrives there as the time runs out; the turn the clips make is kept. The travel
    /// left is the tick's own continued at its pace, so a clip that does not travel is not
    /// warped. Setting a name that is warping again moves its target and restarts its time;
    /// several names warp one after another in the order they were first set. Fails for an
    /// entity with no animation graph or whose character's root motion is off, an empty name, a
    /// position that is not finite and `seconds` not above zero.
    pub animation_warp_target: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        position: AckeeVec3,
        seconds: f32,
    ) -> AckeeStatus,
    /// Stops the warp `name`, warping or waiting; the root motion is the clips' own again. Fails
    /// for an entity with no animation graph and a name that is not set.
    pub animation_clear_warp: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// What the graph's first motion-matching node chose on its last tick, into `out` (or null),
    /// and the clip it plays into `clip` (up to `capacity` bytes, not terminated;
    /// `out->clip_length` is the whole length). The first ask starts writing the entity's ticks
    /// down (the animation debugger's record, kept for it from then on), so it answers from the
    /// next tick. False for an entity with no animation graph, no motion-matching node, and
    /// until then. In a parallel tick only for the callback's own entity.
    pub animation_match_state: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeMatchState,
        clip: *mut c_char,
        capacity: usize,
    ) -> bool,
    /// Whether the entity can play the clip `clip` (ABI 1.1's `animation_play` would take it):
    /// its animator has a clip of that name. False for an entity with no animator.
    pub animation_has_clip:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, clip: AckeeStr) -> bool,

    // Procedural volumes (Phases 79c and 79d, ADR 0114): a runtime volume (a `procedural`
    // section marked `runtime`) generates its point graph's cells round the streaming sources,
    // or the cells gameplay asks for, and spawns what they place as entities named
    // `<stem>#<key>`. `ACKEE_PROCEDURAL_MINOR`.
    /// The cells the runtime volume `volume` holds now and each one's output hash (FNV-1a of
    /// its bytes, the same on every machine), in cell order (x, then z), as many as fit into
    /// `out` (`capacity` of them; null with 0 to count). Returns how many there are; 0 for an
    /// entity that is not a runtime volume.
    pub procedural_cells: unsafe extern "C" fn(
        host: *mut c_void,
        volume: AckeeEntity,
        out: *mut AckeeProceduralCell,
        capacity: u32,
    ) -> u32,
    /// Gives the runtime volume the cells to hold, in the order to make them (within its
    /// budget a frame), in place of the cells round the streaming sources, from the end of the
    /// frame; an empty list holds none. False for an entity that is not a runtime volume.
    /// Refused in a parallel tick.
    pub procedural_request_cells: unsafe extern "C" fn(
        host: *mut c_void,
        volume: AckeeEntity,
        cells: *const AckeeCellXZ,
        count: u32,
    ) -> bool,
    /// Hands the runtime volume back to the streaming sources (undoes
    /// [`AckeeApi::procedural_request_cells`]). False for an entity that is not a runtime volume.
    /// Refused in a parallel tick.
    pub procedural_follow_sources:
        unsafe extern "C" fn(host: *mut c_void, volume: AckeeEntity) -> bool,
    /// The instances the runtime volume has spawned within `radius` metres of `center` (both in
    /// the world), nearest first (equal distances by entity), as many as fit into `entities`
    /// (`capacity`; null with 0 to count). Returns how many there are; 0 for an entity that is
    /// not a runtime volume, and a centre or radius that is not finite.
    pub procedural_instances_near: unsafe extern "C" fn(
        host: *mut c_void,
        volume: AckeeEntity,
        center: AckeeVec3,
        radius: f32,
        entities: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// The key of the point a generated instance stands on (the `#<key>` of its name), the same
    /// each time its cell is made: what gameplay keeps per-instance state by. 0 for an entity
    /// that is not a generated instance.
    pub procedural_point_key: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u64,
    /// Removes the instance `key` from the runtime volume for good: a `Removed` edit, so the
    /// cell made again leaves it out, and the instance (with its children) despawned at the end
    /// of the frame if its cell is held now. False for an entity that is not a runtime volume
    /// and key 0. Refused in a parallel tick.
    pub procedural_remove:
        unsafe extern "C" fn(host: *mut c_void, volume: AckeeEntity, key: u64) -> bool,

    // Spawning with values (Phase 91): a prefab whose gameplay components' fields are set from
    // the start, before any of them ticks. `ACKEE_SPAWN_WITH_MINOR`.
    /// Spawns the prefab `path` as ABI 1.1's `spawn_prefab` does (its components added at the end
    /// of the frame), with fields of its gameplay components set as they are added: `fields`
    /// holds `count` pairs of strings (a component's type, `Type` or `module.Type`, then its
    /// field's name) and `values` the `count` values, in the same order. Each value must convert
    /// to its field's type, as `component_set_field` converts it; a component the prefab turns
    /// out not to have is skipped (logged). Returns the entity, or null (nothing spawned) for an
    /// empty path, a type or field the host does not know, a value of the wrong type, and the two
    /// counts differing. Refused in a parallel tick.
    pub prefab_spawn_with: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        transform: *const AckeeTransform,
        fields: *const AckeeStr,
        field_count: u32,
        values: *const AckeeValue,
        value_count: u32,
    ) -> AckeeEntity,

    // Cinematics (Phase 81, ADR 0118): the sequences ABI 1.28's `sequence_play` starts (the
    // same handles), cinematic rigs (`cine_camera` sections) and the take recorder, all on the
    // fixed tick. `ACKEE_CINEMATICS_MINOR`.
    /// Holds the playing sequence `handle` where it is (`paused`), or lets it go on: held, its
    /// moments and tracks stop moving and its fade, takes' poses and cameras stay; `sequence_time`
    /// keeps answering. Paused before its first tick, it does not start until let go. False for a
    /// handle not playing. Refused in a parallel tick.
    pub sequence_pause: unsafe extern "C" fn(host: *mut c_void, handle: u32, paused: bool) -> bool,
    /// Jumps the playing sequence `handle` to `seconds`: on its next tick (paused or not) its
    /// tracks are written at that time and only the moments exactly at it happen (as keys at 0
    /// do on the first tick), none of those skipped over; then it goes on from there.
    /// `sequence_time` answers the time sought at once. A time past the end is the end. False for
    /// a handle not playing and a time that is not finite or below 0. Refused in a parallel tick.
    pub sequence_seek: unsafe extern "C" fn(host: *mut c_void, handle: u32, seconds: f32) -> bool,
    /// Before the sequence's first tick, plays every track, cut, take and key naming `path` on
    /// `entity` instead, and those naming a path under it on the entity found under `entity` by
    /// the rest (a cutscene played on whichever character the player has). False once it has
    /// started, for a handle not playing, a dead entity and a path none of its tracks names.
    /// Refused in a parallel tick.
    pub sequence_bind: unsafe extern "C" fn(
        host: *mut c_void,
        handle: u32,
        path: AckeeStr,
        entity: AckeeEntity,
    ) -> bool,
    /// Starts the shot `shot` of the `*.sequence.ron` at `path` alone, as `sequence_play` starts a
    /// sequence (its handle, its first moments on the next fixed tick), from the shot's start,
    /// and stops it at the shot's end, where its moments are no longer reached; it leaves what its
    /// `stop` setting says. 0 for a sequence that does not load and a shot it has not got.
    /// Refused in a parallel tick.
    pub sequence_play_shot:
        unsafe extern "C" fn(host: *mut c_void, path: AckeeStr, shot: AckeeStr) -> u32,
    /// How far a sequence's fade covers the frame now, 0 (clear) to 1; 0 without one.
    pub sequence_fade: unsafe extern "C" fn(host: *mut c_void) -> f32,
    /// Sets the cinematic rig on `camera`'s keyable number `control` (`ACKEE_CINE_*`), as a
    /// sequence's track keys it; the camera moves on the next fixed step. False for an entity
    /// with no rig, an unknown control and a value that is not finite. In a parallel tick only
    /// for the callback's own entity.
    pub cine_camera_set: unsafe extern "C" fn(
        host: *mut c_void,
        camera: AckeeEntity,
        control: u32,
        value: f32,
    ) -> bool,
    /// The cinematic rig on `camera`'s keyable number `control` (`ACKEE_CINE_*`); NaN for an
    /// entity with no rig and an unknown control.
    pub cine_camera_get:
        unsafe extern "C" fn(host: *mut c_void, camera: AckeeEntity, control: u32) -> f32,
    /// Aims the rig on `camera` at the entity at the path `target` from the next fixed step, its
    /// aim closing most of the gap in `lag` seconds (0 at once); an empty `target` stops it
    /// aiming. An earlier look-at's offset from its target is kept. False for an entity with no
    /// rig and a lag that is not finite or below 0. In a parallel tick only for the callback's own
    /// entity.
    pub cine_camera_look_at: unsafe extern "C" fn(
        host: *mut c_void,
        camera: AckeeEntity,
        target: AckeeStr,
        lag: f32,
    ) -> bool,
    /// Focuses the rig on `camera`'s lens on the entity at the path `target`, `offset` metres
    /// further (its `ACKEE_CINE_FOCUS_OFFSET`, set too), closing most of the gap in `lag` seconds;
    /// an empty `target` stops it focusing. False for an entity with no rig, an offset that is not
    /// finite and a lag that is not finite or below 0. In a parallel tick only for the callback's
    /// own entity.
    pub cine_camera_focus_on: unsafe extern "C" fn(
        host: *mut c_void,
        camera: AckeeEntity,
        target: AckeeStr,
        offset: f32,
        lag: f32,
    ) -> bool,
    /// Starts recording a take: at the end of every fixed tick, the transforms of the entities at
    /// the `count` paths `targets` (0: every named top-level entity) and the camera the frame is
    /// drawn from, the world as it is now its first key. False while a take records (gameplay's
    /// or `--record-take`'s) and for a path that is not UTF-8. Refused in a parallel tick.
    pub take_record_start:
        unsafe extern "C" fn(host: *mut c_void, targets: *const AckeeStr, count: usize) -> bool,
    /// Stops the take and writes it as a sequence (a property track for each part of a transform
    /// that moved, a cut wherever the camera changed) to `path` under the save directory, which
    /// must be relative, without `..`, and end in `.sequence.ron`. False with no take recording
    /// (the CLI's included) and for such a path, which leaves it recording; a file that cannot be
    /// written also leaves it recording. Refused in a parallel tick.
    pub take_record_stop: unsafe extern "C" fn(host: *mut c_void, path: AckeeStr) -> bool,

    // UI designer (Phase 82, ADR 0115): text assets, which the SDKs' own layouts load and
    // reload (`Ui::load`, `Ui::reload_if_changed`), and layouts the engine holds for code that
    // cannot hold an SDK object (graphs), laid out and drawn with the Rust SDK's own layout code
    // and widget kit, so they draw exactly what a module's `Ui` draws. `ACKEE_UI_DESIGNER_MINOR`.
    /// Reads the UTF-8 text asset at `path` (`length` bytes; relative to the asset directory,
    /// from a mounted pack or the disk) into `out`, up to `capacity` bytes and with no
    /// terminator (null `out` asks only the length). Returns the text's whole length in bytes;
    /// `ACKEE_ASSET_MISSING` (`SIZE_MAX`) for a file that is not there, a path that is absolute
    /// or goes up (`..`), and a file that is not UTF-8. Refused in a parallel tick.
    pub asset_read_text: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// A number that changes whenever the asset at `path` changes (the editor's designer saves
    /// it; it is written again): 1 the first time it is asked of, one more each time it is found
    /// changed since it was last asked of. 0 for a file that is not there and the paths
    /// `asset_read_text` refuses. A packed file does not change. Refused in a parallel tick (0).
    pub asset_generation:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> u64,
    /// Opens the `*.ui.ron` layout at `path` as the engine's own: read as `asset_read_text`
    /// reads, kept with its values, theme, animations and widget state. Returns its handle (1 and
    /// up), 0 when the file does not read or is not a layout (the reason is logged). The layout
    /// reloads in place when its file changes (`asset_generation`), the next time it is drawn.
    /// Refused in a parallel tick.
    pub ui_layout_open:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, length: usize) -> u32,
    /// Closes the layout `ui`, taking it off the stack of screens if it is on it (its input
    /// context made inactive). False for a handle not open. Refused in a parallel tick.
    pub ui_layout_close: unsafe extern "C" fn(host: *mut c_void, ui: u32) -> bool,
    /// Sets the value `name` the layout `ui` reads to a number. False for a handle not open and
    /// an empty name. Refused in a parallel tick.
    pub ui_layout_set_number:
        unsafe extern "C" fn(host: *mut c_void, ui: u32, name: AckeeStr, value: f64) -> bool,
    /// Sets the value `name` the layout `ui` reads to text. As `ui_layout_set_number`.
    pub ui_layout_set_text:
        unsafe extern "C" fn(host: *mut c_void, ui: u32, name: AckeeStr, value: AckeeStr) -> bool,
    /// Sets the value `name` the layout `ui` reads to a bool. As `ui_layout_set_number`.
    pub ui_layout_set_bool:
        unsafe extern "C" fn(host: *mut c_void, ui: u32, name: AckeeStr, value: bool) -> bool,
    /// The value `name` of the layout `ui` as a number (what its widgets wrote, or what was
    /// set): a bool is 1 or 0, text and a value not set are 0. NaN for a handle not open.
    /// Refused in a parallel tick (NaN).
    pub ui_layout_get_number:
        unsafe extern "C" fn(host: *mut c_void, ui: u32, name: AckeeStr) -> f64,
    /// The value `name` of the layout `ui` as text (a text field's), written to `out` up to
    /// `capacity` bytes; returns its whole length. 0 for a value that is not text, a handle not
    /// open and in a parallel tick.
    pub ui_layout_get_text: unsafe extern "C" fn(
        host: *mut c_void,
        ui: u32,
        name: AckeeStr,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Draws the layout `ui` with its theme `theme` from now on (the base styles for an empty
    /// name or one the layout has not got). False for a handle not open. Refused in a parallel
    /// tick.
    pub ui_layout_set_theme:
        unsafe extern "C" fn(host: *mut c_void, ui: u32, theme: AckeeStr) -> bool,
    /// Starts the layout `ui`'s animation `animation` (82c). False for a handle not open and an
    /// animation it has not got. Refused in a parallel tick.
    pub ui_layout_play:
        unsafe extern "C" fn(host: *mut c_void, ui: u32, animation: AckeeStr) -> bool,
    /// Tweens the layout `ui` to its state `state` by its transition (82c). False for a handle
    /// not open and a state it has not got. Refused in a parallel tick.
    pub ui_layout_go_to: unsafe extern "C" fn(host: *mut c_void, ui: u32, state: AckeeStr) -> bool,
    /// Draws the layout `ui` this frame as a module's `Ui::draw` does, with the engine's input,
    /// on the caller's canvas: first its file is reloaded if it changed and its animations move
    /// on by the frame's time (once a frame, as a module's `ui.update(dt)`), then it is laid out
    /// on the screen and drawn with the widget kit. Returns whether the player asked to go back
    /// (Escape, the pad's east button). False for a handle not open. Refused in a parallel tick.
    pub ui_layout_draw: unsafe extern "C" fn(host: *mut c_void, ui: u32) -> bool,
    /// Whether the node with the id `id` was used in the layout `ui`'s last draw: a button
    /// pressed, a widget changed. False for a handle not open. Refused in a parallel tick.
    pub ui_layout_fired: unsafe extern "C" fn(host: *mut c_void, ui: u32, id: AckeeStr) -> bool,
    /// Opens the layout `ui` as the screen `name` on top of the engine's stack of screens (82d),
    /// making its layout's input context active. False for a handle not open, one already on the
    /// stack and an empty name. Refused in a parallel tick.
    pub ui_screen_push: unsafe extern "C" fn(host: *mut c_void, ui: u32, name: AckeeStr) -> bool,
    /// Closes the top screen (its layout stays open), making its input context inactive. False
    /// with no screen. Refused in a parallel tick.
    pub ui_screen_pop: unsafe extern "C" fn(host: *mut c_void) -> bool,
    /// The top screen's name, written to `out` up to `capacity` bytes; returns its whole length,
    /// 0 with no screen and in a parallel tick.
    pub ui_screen_top:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,
    /// Draws every screen of the stack, bottom first, as a module's `Screens::draw` does: only
    /// the top one gets the input, a modal top screen dims those under it, and each is reloaded
    /// and moved on as `ui_layout_draw` does. Back closes the top screen unless its layout says
    /// `back: false`; returns whether it did. False with no screen. Refused in a parallel tick.
    pub ui_screens_draw: unsafe extern "C" fn(host: *mut c_void) -> bool,

    // Low latency (ADR 0126): the GPU driver's low latency mode for the window (NVIDIA Reflex),
    // which `graphics_get` and `graphics_set` also reach by name (`low_latency`), with what a
    // name cannot carry: the technology, the reason there is none, and the whole latency
    // report. Added on 2026-11-09, before 1.51 shipped. `ACKEE_LOW_LATENCY_MINOR`.
    /// The technology the window's low latency mode would run on: [`ACKEE_LATENCY_TECH_NONE`]
    /// (0) where it has none, [`ACKEE_LATENCY_TECH_NVIDIA_REFLEX`] (1). 0 without a renderer.
    /// Refused in a parallel tick.
    pub low_latency_technology: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// Why there is none, written to `out` up to `capacity` bytes with no terminator (null `out`
    /// asks only the length); returns its whole length, 0 where a technology is available.
    /// Refused in a parallel tick.
    pub low_latency_reason:
        unsafe extern "C" fn(host: *mut c_void, out: *mut c_char, capacity: usize) -> usize,
    /// Asks for a mode: [`ACKEE_LOW_LATENCY_OFF`] (0), [`ACKEE_LOW_LATENCY_ON`] (1),
    /// [`ACKEE_LOW_LATENCY_BOOST`] (2). Kept on any machine with a renderer and acted on where a
    /// technology is available. False for a mode that is not one, and without a renderer.
    /// Refused in a parallel tick.
    pub low_latency_set: unsafe extern "C" fn(host: *mut c_void, mode: u32) -> bool,
    /// The mode asked for (`ACKEE_LOW_LATENCY_*`); 0 without a renderer. Refused in a parallel
    /// tick.
    pub low_latency_get: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// The latest latency figures into `out` (a versioned struct: set `struct_size`). False,
    /// with `out` zeroed but for its size, before the first frame was presented and without a
    /// renderer. Refused in a parallel tick, which leaves `out` as it was.
    pub latency_report:
        unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeLatencyReport) -> bool,

    // ----- ABI 1.52 (Phase 26): data components, systems and module resources. -------------
    // `ACKEE_DATA_SYSTEMS_MINOR`.
    /// The next run of rows of the running system's query `query` (its index in
    /// [`AckeeSystemInfo::queries`]) into `out`; false, with `out` zeroed, once the walk is done,
    /// after which the next call starts it again. A parallel system's first query walks only
    /// the piece its call was given. False outside a system's `run`.
    pub system_query_next:
        unsafe extern "C" fn(host: *mut c_void, query: u32, out: *mut AckeeChunk) -> bool,
    /// Stamps rows `first..first + count` of the last run of query `query` as changed in its
    /// `column`th column, which must be a `WRITE` or `WRITE_MARKED` term's. Returns how many rows
    /// were stamped (rows past the run are ignored).
    pub system_mark_changed: unsafe extern "C" fn(
        host: *mut c_void,
        query: u32,
        column: u32,
        first: u32,
        count: u32,
    ) -> u32,
    /// The running system's resource `index` (in [`AckeeSystemInfo::resources`]); write through
    /// it only if the system declared a write. Null outside a system's `run` and for an index
    /// it did not declare.
    pub system_resource: unsafe extern "C" fn(host: *mut c_void, index: u32) -> *mut c_void,
    /// A handle for a data component, or for one of the engine components a query can name
    /// (`Transform`, `GlobalTransform`, `Parent`), named as a query term names it; 0 for one
    /// nothing has. Handles last as long as the component's module.
    pub data_handle: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr) -> u32,
    /// A handle for a module resource; 0 for one nothing has.
    pub resource_handle: unsafe extern "C" fn(host: *mut c_void, name: AckeeStr) -> u32,
    /// The entity's data component (by handle), for a behaviour or a main-thread system: valid
    /// until the callback returns or it next changes the world's shape. Taken for writing
    /// (`write`), it stamps the component changed. Null for an entity without it, and for a
    /// write to `GlobalTransform` or `Parent`. In a parallel tick, only the callback's own
    /// entity.
    pub data_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        data: u32,
        write: bool,
    ) -> *mut c_void,
    /// A module resource (by handle), for a behaviour or a main-thread system, valid until the
    /// callback returns. Null for one with no value. Refused in a parallel tick.
    pub resource_get:
        unsafe extern "C" fn(host: *mut c_void, resource: u32, write: bool) -> *mut c_void,
    /// Queues spawning an entity with `count` data components (`data[i]`'s value copied from
    /// `values[i]`), applied in the stage's serial order. Returns a placeholder entity (its
    /// generation 0) that the same queue's later commands, and entity fields of the values it
    /// queues, may name; it becomes the real entity when the queue is applied. A zeroed entity
    /// when refused: a system that did not declare commands, a handle that is not a data
    /// component's, a component given twice.
    pub command_spawn: unsafe extern "C" fn(
        host: *mut c_void,
        data: *const u32,
        values: *const *const c_void,
        count: u32,
    ) -> AckeeEntity,
    /// Queues inserting (or replacing) a data component on `entity`, its value copied from
    /// `value` now.
    pub command_insert: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        data: u32,
        value: *const c_void,
    ) -> bool,
    /// Queues removing a data component from `entity`.
    pub command_remove:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, data: u32) -> bool,
    /// Queues despawning `entity` (and, as every despawn does, its children), ending the play
    /// of its behaviours.
    pub command_despawn: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,

    // ----- ABI 1.53: Steam Input pads. ----------------------------------------------------
    // `ACKEE_STEAM_INPUT_MINOR`.
    /// Whether a pad (`pad` as the pad calls take it: 0 the player's pad, 1 to 8 a slot) is
    /// one Steam Input reads (Phase 60b): its buttons and sticks reach the game only as the
    /// input map's actions, bound in Steam, and `[icon=...]` shows Steam's glyphs for it. True
    /// from the frame the pad connects, before anything on it is pressed (a replay, which
    /// keeps only the actions, from the pad's first recorded action). False for a pad the
    /// engine reads itself, for no such pad, and wherever the game runs without Steam Input
    /// (no Steam, `ackee run` without the shim, Steam Input off for the game).
    pub pad_steam_input: unsafe extern "C" fn(host: *mut c_void, pad: u32) -> bool,

    // ----- ABI 1.53: a navigation link's ends and the wall clock (ADR 0153). ----------------
    // `ACKEE_NAV_LINK_ENDS_MINOR` and `ACKEE_CLOCK_MINOR`. Added before 1.53 shipped, after
    // `pad_steam_input`.
    /// Fills `out` with the navigation link of the entity `link` (the one with the scene's
    /// `nav_link` section): where it starts and ends in the world, its kind, its snap radius
    /// and cost, and whether it goes both ways, is switched on and is joined to the navigation
    /// (ABI 1.53). The ends are the link's own, as the scene placed them and as the navigation
    /// was last built with them; a path through the link hands back the points on the floor
    /// nearest them. False, leaving `out` alone, where the scene has no navigation or its
    /// navigation has no such link: an entity without a `nav_link`, a link no walking agent may
    /// use, or one generated from a ledge, which has no entity.
    pub nav_link:
        unsafe extern "C" fn(host: *mut c_void, link: AckeeEntity, out: *mut AckeeNavLink) -> bool,
    /// Fills `out` with the date and time (ABI 1.53): seconds since 1970-01-01 00:00:00 UTC and
    /// the machine's local offset from UTC. For stamping a save and showing a clock, not for
    /// the simulation: two machines in a network session read two clocks. In a run that does
    /// not take real time, and in a replay, the answer is one that repeats
    /// ([`ACKEE_CLOCK_SIMULATED`]). False, leaving `out` alone, for a null `out`.
    pub clock_now: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeClock) -> bool,

    // ----- ABI 1.54: runtime meshes (ADR 0154). -------------------------------------------
    // `ACKEE_RUNTIME_MESHES_MINOR`. Geometry gameplay builds while the game runs: a road
    // along a curve, a fence the player drags out, a mesh it edits.
    /// Makes a mesh from vertex data (ABI 1.54) and answers its handle, 0 when refused.
    /// `positions` and `normals` are one per vertex (`normal_count` equal to
    /// `position_count`); `uvs` and `colors` are one per vertex too, or none (count 0: UVs of
    /// zero, colours of white). `indices` are a triangle list, counter-clockwise front faces,
    /// each below `position_count`. `submeshes` split `indices` into runs, each worn with the
    /// material in its `material_slot`; none is one submesh of every index in slot 0. Refused
    /// for no vertices, a count that does not match, an index count not a multiple of three,
    /// an index past the vertices, a submesh outside `indices` or not whole triangles, and a
    /// value that is not finite. The mesh is uploaded at the end of the frame; its bounds are
    /// its vertices'.
    pub mesh_create: unsafe extern "C" fn(
        host: *mut c_void,
        positions: *const AckeeVec3,
        position_count: u32,
        normals: *const AckeeVec3,
        normal_count: u32,
        uvs: *const AckeeVec2,
        uv_count: u32,
        colors: *const AckeeColor,
        color_count: u32,
        indices: *const u32,
        index_count: u32,
        submeshes: *const AckeeSubmesh,
        submesh_count: u32,
    ) -> u32,
    /// Replaces mesh `mesh`'s geometry with the data given, checked as [`AckeeApi::mesh_create`]
    /// checks it (ABI 1.54). Every entity wearing it is drawn with the new geometry, and new
    /// bounds, from the end of the frame; a collider made from it is made again. False for a
    /// mesh that is not there and for data refused.
    pub mesh_update: unsafe extern "C" fn(
        host: *mut c_void,
        mesh: u32,
        positions: *const AckeeVec3,
        position_count: u32,
        normals: *const AckeeVec3,
        normal_count: u32,
        uvs: *const AckeeVec2,
        uv_count: u32,
        colors: *const AckeeColor,
        color_count: u32,
        indices: *const u32,
        index_count: u32,
        submeshes: *const AckeeSubmesh,
        submesh_count: u32,
    ) -> bool,
    /// Frees mesh `mesh` (ABI 1.54). Entities wearing it stop being drawn with it (and lose
    /// its collider) at the end of the frame, and stay alive. False for a mesh that is not
    /// there.
    pub mesh_destroy: unsafe extern "C" fn(host: *mut c_void, mesh: u32) -> bool,
    /// Makes a material from parameters (ABI 1.54) and answers its handle, 0 when refused:
    /// lit, and blended where the base colour's alpha is below 1. `texture` (UTF-8, not
    /// terminated, relative to the asset directory; empty for none) is an sRGB image the base
    /// colour multiplies, tiled by `uv_scale`. Refused for a value that is not finite and a
    /// path that leaves the asset directory.
    pub material_create: unsafe extern "C" fn(
        host: *mut c_void,
        desc: *const AckeeMaterialDesc,
        texture: *const c_char,
        texture_len: usize,
    ) -> u32,
    /// The handle of the material file `path` (`*.material.ron`, relative to the asset
    /// directory; UTF-8, not terminated), loaded the first time it is asked for and the same
    /// handle after (ABI 1.54). 0 for an empty path and one leaving the asset directory; a
    /// file that will not load draws as the default material, as a scene's would.
    pub material_load:
        unsafe extern "C" fn(host: *mut c_void, path: *const c_char, path_len: usize) -> u32,
    /// Frees material `material` (ABI 1.54); entities wearing it draw with the default
    /// material from the end of the frame. False for a material that is not there.
    pub material_destroy: unsafe extern "C" fn(host: *mut c_void, material: u32) -> bool,
    /// Spawns an entity at `transform` (null: the identity) wearing mesh `mesh`, submesh slot
    /// `i` in `materials[i]` (a slot past the list, or a material 0, wears the default
    /// material) (ABI 1.54). `flags`: `ACKEE_MESH_COLLIDER`. The entity is an ordinary one:
    /// `set_transform` in the same frame takes, and `despawn` removes it. The null entity for
    /// a mesh that is not there.
    pub mesh_spawn: unsafe extern "C" fn(
        host: *mut c_void,
        mesh: u32,
        materials: *const u32,
        material_count: u32,
        transform: *const AckeeTransform,
        flags: u32,
    ) -> AckeeEntity,
    /// Gives `entity` mesh `mesh` to wear, with `materials` and `flags` as
    /// [`AckeeApi::mesh_spawn`] takes them, in place of any mesh it wore (ABI 1.54). Mesh 0
    /// takes the runtime mesh it wears off. False for a dead entity and a mesh that is not
    /// there.
    pub mesh_set_of: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        mesh: u32,
        materials: *const u32,
        material_count: u32,
        flags: u32,
    ) -> bool,

    // ----- ABI 1.55: runtime terraforming (ADR 0155). -------------------------------------
    // `ACKEE_TERRAFORM_MINOR`. The ground under a city builder's roads and buildings, and a
    // landscaping tool. Every terrain whose ground the edit reaches changes, at once for
    // `terrain_height_at` and the others, and for drawing, colliders and foliage at the end
    // of the frame. Changes stay while the game runs (an evicted tile keeps them) and are not
    // written to the terrain's files or to a save slot: a game that saves keeps what it did
    // and does it again after loading.
    /// Sculpts the ground in a circle (ABI 1.55): `desc` says how, where and how much. True
    /// when ground changed; false for a null `desc`, a value that is not finite, an unknown
    /// tool and a circle off every terrain.
    pub terrain_sculpt:
        unsafe extern "C" fn(host: *mut c_void, desc: *const AckeeTerrainSculpt) -> bool,
    /// Levels the ground along a path (ABI 1.55): across `width` metres it takes the height of
    /// the path (each point's `y`, in the world, linear between points), and over `falloff`
    /// metres either side it eases back to the ground that was there, a road's bed with its
    /// cut and fill. One point levels a disc. `flags`: `ACKEE_TERRAIN_CLEAR_TREES`,
    /// `ACKEE_TERRAIN_CLEAR_GRASS`, which clear across the width and the inner half of the
    /// falloff. True when ground changed; false for no points, more than 4,096, a value that
    /// is not finite or negative, and a path off every terrain.
    pub terrain_flatten_path: unsafe extern "C" fn(
        host: *mut c_void,
        points: *const AckeeVec3,
        point_count: u32,
        width: f32,
        falloff: f32,
        flags: u32,
    ) -> bool,
    /// Paints splat layer `layer` (its name in the terrain's manifest; UTF-8, not terminated)
    /// in a circle at `center` (ABI 1.55): `amount` (0 to 1) of it at the centre, full within
    /// `hardness` (0 to 1) of `radius`, easing out to the edge. True when ground changed;
    /// false for a layer no terrain there has, a value that is not finite and a circle off
    /// every terrain.
    pub terrain_paint: unsafe extern "C" fn(
        host: *mut c_void,
        layer: *const c_char,
        layer_len: usize,
        center: AckeeVec3,
        radius: f32,
        hardness: f32,
        amount: f32,
    ) -> bool,

    // ----- ABI 1.56: rules (ADR 0156). -----------------------------------------------------
    // `ACKEE_RULES_MINOR`. Every named system of the schedule, the engine's (`physics`,
    // `water`, `crowds`, ...) and the modules' (`module.system`), is a rule: an entity with its
    // name, stage and whether it runs. A rule switched off keeps its place in the order and runs
    // again when it is switched on. A switch takes effect at the start of the next stage. The
    // calls are refused in a parallel tick and a parallel system.
    /// How many rules the schedule has (ABI 1.56).
    pub rule_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// Writes up to `capacity` bytes of the `index`th rule's name to `out`, in the schedule's
    /// order (stage by stage), and returns its full length; 0 past the last (ABI 1.56).
    pub rule_name: unsafe extern "C" fn(
        host: *mut c_void,
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// What the rule `name` (UTF-8, not terminated) is doing: `ACKEE_RULE_ON`, `_OFF`,
    /// `_REPLACED`, or `ACKEE_RULE_UNKNOWN` (ABI 1.56).
    pub rule_state:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, name_len: usize) -> i32,
    /// The stage the rule `name` runs in (an `ACKEE_STAGE_*` constant), or
    /// `ACKEE_RULE_UNKNOWN` (ABI 1.56).
    pub rule_stage:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, name_len: usize) -> i32,
    /// Switches the rule `name` on or off (ABI 1.56). False for an unknown name, and for
    /// switching on a rule a module system replaces.
    pub rule_set_enabled: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_len: usize,
        enabled: bool,
    ) -> bool,

    // ABI 1.57 (ADR 0157): engine components a query can name, each with a schema: its size,
    // version, flags and fields (name, `ACKEE_PROPERTY_*` type and byte offset). A layout is
    // frozen once published; a changed one gets a new name. `ACKEE_ENGINE_DATA_MINOR`.
    /// How many engine components a query can name.
    pub engine_component_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// The `index`th engine component's name, written to `out` (up to `capacity` bytes, not
    /// NUL-terminated); returns its full length, 0 past the end.
    pub engine_component_name: unsafe extern "C" fn(
        host: *mut c_void,
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Fills `out` with the schema of the engine component `name`; false for no such component.
    pub component_schema: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_len: usize,
        out: *mut AckeeComponentSchema,
    ) -> bool,
    /// The `index`th field of the engine component `name`: fills `out` (may be null) with its
    /// type and offset and writes its name to `field_name` (up to `capacity` bytes, not
    /// NUL-terminated). Returns the name's full length; 0 past the end or for no such component.
    pub component_field: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_len: usize,
        index: u32,
        out: *mut AckeeComponentField,
        field_name: *mut c_char,
        capacity: usize,
    ) -> usize,

    // ABI 1.58 (ADR 0158): triggers. A system whose [`AckeeSystemInfo::trigger`] is not
    // `ACKEE_TRIGGER_EVERY_RUN` runs only when it fired, and reads what fired it here.
    // `ACKEE_TRIGGERS_MINOR`.
    /// Raises the event `event` with `data_size` bytes of `data` (plain data, copied; none for
    /// 0), on `entity` or, for the zeroed entity, on the whole world. Systems triggered by it run
    /// when their stage next does, and observers of it on the entity at the end of the stage.
    ///
    /// From a behaviour or a main-thread system the event is raised at once; any other system
    /// queues it with its commands (so it must declare `ACKEE_SYSTEM_COMMANDS`), and a parallel
    /// tick with its own. False for an empty name, a dead entity, more than
    /// [`ACKEE_EVENT_MAX_DATA`] bytes, or a system that may not queue.
    pub event_send: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        event: *const c_char,
        event_len: usize,
        data: *const u8,
        data_size: u32,
    ) -> bool,
    /// How many things fired the running system: the events raised, or the entities its subject
    /// was added to, changed on or removed from, since it last ran. 0 for a system without a
    /// trigger and outside a system.
    pub system_event_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// The `index`th thing that fired the running system, oldest first; false past the end.
    pub system_event:
        unsafe extern "C" fn(host: *mut c_void, index: u32, out: *mut AckeeSystemEvent) -> bool,

    // ----- ABI 1.59 -------------------------------------------------------------------------
    /// The time step of the running system, or of the rule whose function is running, in
    /// seconds: the fixed step in the fixed update, and the frame's time in any other stage and
    /// outside them.
    pub system_delta: unsafe extern "C" fn(host: *mut c_void) -> f32,

    // ----- ABI 1.60: holes, tunnels and the underground view (ADR 0160). ----------------------
    // `ACKEE_TUNNELS_MINOR`. Like the terraforming calls, each changes every terrain it reaches
    // (a tunnel, the first with a hill on its path), at once for the height queries and at the
    // end of the frame for drawing and colliders, and nothing of it is saved.
    /// Takes the ground away in a circle (ABI 1.60): the cells whose centre is within `radius`
    /// of `center` are not drawn or collided with, `terrain_height_at` finds nothing there, and
    /// their trees and grass go. True when a cell changed; false for a value that is not
    /// finite, a radius that is not positive and a circle off every terrain.
    pub terrain_cut_holes:
        unsafe extern "C" fn(host: *mut c_void, center: AckeeVec3, radius: f32) -> bool,
    /// Gives the ground back in a circle, at the height it had (ABI 1.60). Trees and grass do not
    /// come back. True when a cell changed.
    pub terrain_fill_holes:
        unsafe extern "C" fn(host: *mut c_void, center: AckeeVec3, radius: f32) -> bool,
    /// Whether a point is over a hole with no ground of any terrain there (ABI 1.60): what tells
    /// a hole from a point off the terrain, where `terrain_height_at` is false too.
    pub terrain_is_hole_at: unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32) -> bool,
    /// Builds a tunnel (ABI 1.60) and answers its entity, zeroed when there is none. `points`
    /// are the middle of its floor; it is `2 * radius` wide and `1.5 * radius` tall. Wherever
    /// the path runs into a hillside the ground is cut open and the cut framed; the inside gets
    /// a collider (not with `ACKEE_TUNNEL_NO_COLLIDER`), and neither sky light, rain nor snow. A
    /// path through several hills makes one tunnel of several tubes. `materials`: the lining's,
    /// the floor's and the outside's, from `material_create` or `material_load`; concrete where
    /// there is none. The entity has the query term `"Tunnel"`. None for fewer than 2 points or
    /// more than 4,096, a stretch steeper than one in one, a value that is not finite, and a
    /// path no hill covers.
    pub terrain_tunnel_create: unsafe extern "C" fn(
        host: *mut c_void,
        points: *const AckeeVec3,
        point_count: u32,
        radius: f32,
        materials: *const u32,
        material_count: u32,
        flags: u32,
    ) -> AckeeEntity,
    /// Removes a tunnel and fills the openings it cut (ABI 1.60), but not a hole that was there
    /// before it or that another tunnel still needs. Despawning the entity does the same at the
    /// end of the frame. False for an entity that is no tunnel.
    pub terrain_tunnel_remove: unsafe extern "C" fn(host: *mut c_void, tunnel: AckeeEntity) -> bool,
    /// How much of every terrain the camera sees through (ABI 1.60), 0 (none, as it starts) to 1
    /// (all): an underground view of tunnels and pipes. Grass and trees are hidden from one half
    /// on. Only drawing changes. False for a value that is not finite.
    pub terrain_set_xray: unsafe extern "C" fn(host: *mut c_void, amount: f32) -> bool,

    // ----- ABI 1.61: water poured, raised, drained and changed (ADR 0161). --------------------
    // `ACKEE_WATER_BODIES_MINOR`. A body of water is an entity, a scene's or one `water_fill`
    // made, with the query term `"WaterBody"`. The ABI 1.35 queries answer for all of them from
    // the next fixed step. Nothing of it is saved.
    /// Pours water onto a terrain at a point (ABI 1.61) and answers the body's entity. It fills
    /// the ground it can run to from there, from the lowest up, at `rate` metres a second, until
    /// it stands at `level` (a world height); with a rate of 0 it is there at once. Past a ridge
    /// it tops, the next hollow fills before the whole rises on. It rises no higher than where it
    /// would run off into an ocean or other water of the scene's, and follows the ground when
    /// that is changed: what is dug beside it fills, and a dam across it parts it in two bodies.
    /// A point already under poured water answers that body, sent to `level`. Zeroed for a point
    /// off every terrain, over a hole, under water of the scene's or not below `level`, and for a
    /// value that is not finite or a negative rate.
    pub water_fill: unsafe extern "C" fn(
        host: *mut c_void,
        point: AckeeVec3,
        level: f32,
        rate: f32,
    ) -> AckeeEntity,
    /// Sends a body to another level at `rate` metres a second (ABI 1.61), at once with a rate of
    /// 0: a flood, a dam's reservoir, a drained dock. A body a scene placed keeps its outline. False
    /// for a river, which has no one level, an entity that is no water, a value that is not finite
    /// and a negative rate.
    pub water_set_level:
        unsafe extern "C" fn(host: *mut c_void, body: AckeeEntity, level: f32, rate: f32) -> bool,
    /// The level a body stands at now, without its waves, as a world height (ABI 1.61): partway,
    /// while it fills or drains. False for a river and an entity that is no water.
    pub water_level_of:
        unsafe extern "C" fn(host: *mut c_void, body: AckeeEntity, out: *mut f32) -> bool,
    /// Changes what a body looks like (ABI 1.61): its colour, each channel 0 to 1, and the metres
    /// of it through which almost nothing is seen. Mud, algae, a spill.
    pub water_set_look: unsafe extern "C" fn(
        host: *mut c_void,
        body: AckeeEntity,
        color: AckeeColor,
        clarity: f32,
    ) -> bool,
    /// Shows water pouring into a body at a point (ABI 1.61): it comes out `width` metres wide
    /// along `direction` at `strength` metres a second, falls to the surface, foams where it
    /// lands and makes a current that carries what floats. It adds no water. Up to 16 to a body.
    pub water_add_inflow: unsafe extern "C" fn(
        host: *mut c_void,
        body: AckeeEntity,
        point: AckeeVec3,
        direction: AckeeVec3,
        strength: f32,
        width: f32,
    ) -> bool,
    /// Stops all that pours into a body (ABI 1.61). True when something did.
    pub water_clear_inflows: unsafe extern "C" fn(host: *mut c_void, body: AckeeEntity) -> bool,
    /// Drains a body at `rate` metres a second and despawns it when it is dry (ABI 1.61), at once
    /// with a rate of 0.
    pub water_remove: unsafe extern "C" fn(host: *mut c_void, body: AckeeEntity, rate: f32) -> bool,
    /// The body whose water is over a point (ABI 1.61), zeroed for none: how a game finds what a
    /// dam parted.
    pub water_body_at: unsafe extern "C" fn(host: *mut c_void, x: f32, z: f32) -> AckeeEntity,
    /// Keeps every ocean there is off a strip of ground (ABI 1.61), `width` metres wide along
    /// `points`, or with `on` false lets it back. An ocean otherwise covers all ground below its
    /// level, so a canal dug to the sea would have water before it is let in, and a dock could
    /// not be drained. `water_fill` fills such ground. True when any of it changed.
    pub water_keep_out: unsafe extern "C" fn(
        host: *mut c_void,
        points: *const AckeeVec3,
        point_count: u32,
        width: f32,
        on: bool,
    ) -> bool,

    // ----- ABI 1.62: large worlds a game edits (ADR 0162). ------------------------------------
    //
    // `ACKEE_WORLD_EDITING_MINOR`.
    /// Builds a road through `points` (ABI 1.62) and answers its entity, zeroed where it cannot be
    /// built. `section` is what it looks like cut across, from left to right: lanes, kerbs,
    /// ditches, a railway's ballast. Each strip wears one of `materials`, by its slot. Where it is
    /// near the ground its sides go down into it, and ground that stands higher beside it is held
    /// back by a wall; over `bridge_above` metres up it is a deck on supports. It has the query
    /// term `"Road"`. Despawning the entity removes it. Nothing for fewer than 2 points or more
    /// than 4096, a bend tighter than the road is wide, a section that is not left to right, and a
    /// path that leaves the world's bounds.
    pub road_build: unsafe extern "C" fn(
        host: *mut c_void,
        points: *const AckeeRoadPoint,
        point_count: u32,
        section: *const AckeeRoadSectionPoint,
        section_count: u32,
        materials: *const u32,
        material_count: u32,
        desc: *const AckeeRoadDesc,
    ) -> AckeeEntity,
    /// Builds a junction between the nearest ends of 2 to 16 `roads` (ABI 1.62) and answers its
    /// entity, zeroed where there is none to build. It paves from the strips whose slot is
    /// `surface_slot` in each road, and takes the strips outside those round its corners.
    /// `materials` are the paving's, the edges' and the stop lines', which are `line_width` metres
    /// wide across each road's mouth, none at 0.
    pub road_junction_build: unsafe extern "C" fn(
        host: *mut c_void,
        roads: *const AckeeEntity,
        road_count: u32,
        materials: *const u32,
        material_count: u32,
        surface_slot: u32,
        line_width: f32,
        flags: u32,
    ) -> AckeeEntity,
    /// Lays a heightmap image on the ground (ABI 1.62): PNG, TIFF, EXR or RAW, a path in the
    /// assets. True when any ground changed; false for a file that cannot be read, which is
    /// logged.
    pub terrain_import_heightmap: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        path_len: usize,
        desc: *const AckeeHeightmapDesc,
    ) -> bool,
    /// Looks over ground to build on (ABI 1.62) and fills in `out`. True when nothing stands
    /// against it. It changes nothing.
    pub terrain_buildable: unsafe extern "C" fn(
        host: *mut c_void,
        area: *const AckeeGroundArea,
        out: *mut AckeeGroundReport,
    ) -> bool,
    /// Levels an area to the world height `height` (ABI 1.62), easing back to the ground round it
    /// over `falloff` metres. `flags`: `ACKEE_TERRAIN_CLEAR_*`. True when any ground changed.
    pub terrain_level_area: unsafe extern "C" fn(
        host: *mut c_void,
        area: *const AckeeGroundArea,
        height: f32,
        falloff: f32,
        flags: u32,
    ) -> bool,
    /// Gives the data overlay `name` its grid (ABI 1.62): a value to a cell, `columns` along X and
    /// then the next row along Z. A value's colour is found between `colors`, spread evenly from
    /// `low` to `high`, and one that is not a number leaves its cell as it is. It is seen once
    /// `overlay_show` shows it. False for a grid and a count of values that differ, no colours, or
    /// more than 2048 cells a side.
    pub overlay_set: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_len: usize,
        desc: *const AckeeOverlayDesc,
        values: *const f32,
        value_count: u32,
        colors: *const AckeeColor,
        color_count: u32,
    ) -> bool,
    /// Tints the world with one overlay (ABI 1.62), `opacity` 0 to 1, in place of the one shown
    /// before; an empty name shows none. False for a name that has no grid.
    pub overlay_show: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_len: usize,
        opacity: f32,
    ) -> bool,
    /// Forgets an overlay (ABI 1.62). False for a name that has none.
    pub overlay_remove:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, name_len: usize) -> bool,
    /// Says which part of the world gameplay may change (ABI 1.62), by X and Z; `y` is not read.
    /// Terraforming stops at its edge, and a road, a tunnel or poured water that starts or passes
    /// outside is refused. Call it again to make it larger. With a `max` that is not past `min` the
    /// world has no bounds, as it starts.
    pub world_set_bounds:
        unsafe extern "C" fn(host: *mut c_void, min: AckeeVec3, max: AckeeVec3) -> bool,
    /// The world's bounds (ABI 1.62). False when it has none.
    pub world_bounds:
        unsafe extern "C" fn(host: *mut c_void, min: *mut AckeeVec3, max: *mut AckeeVec3) -> bool,

    // ----- ABI 1.63: traffic (ADR 0164). ------------------------------------------------------
    //
    // `ACKEE_TRAFFIC_MINOR`.
    /// Adds a one-way lane through `points` (ABI 1.63) and answers its id, 0 where there is none to
    /// add: fewer than 2 points apart or more than 4096, and no width, speed or kinds. Ids are not
    /// used again.
    pub lane_add: unsafe extern "C" fn(
        host: *mut c_void,
        points: *const AckeeVec3,
        point_count: u32,
        desc: *const AckeeLaneDesc,
    ) -> u32,
    /// Lays lanes along a road of `road_build` (ABI 1.63), those beside each other joined for
    /// changing lanes, and answers how many. `out` gets as many ids as fit: first those that go the
    /// way the road was built, from its middle outwards, then those that come back. They go with
    /// the road.
    pub lanes_from_road: unsafe extern "C" fn(
        host: *mut c_void,
        road: AckeeEntity,
        desc: *const AckeeRoadLanes,
        out: *mut u32,
        capacity: u32,
    ) -> u32,
    /// Connects the lanes that end at a junction of `road_junction_build` with those that leave it
    /// (ABI 1.63), none back into the road it came by, and answers how many ways were laid. They are
    /// driven at `speed`, and go with the junction.
    pub lanes_join:
        unsafe extern "C" fn(host: *mut c_void, junction: AckeeEntity, speed: f32) -> u32,
    /// Lets drivers go from the end of one lane into another (ABI 1.63). Where the ends are apart a
    /// curved way is laid between them, itself a lane, driven at `speed`; where ways cross, drivers
    /// take turns, the greater `priority` first. Answers the lane driven after `from`, 0 for lanes
    /// that are not there or share no kinds.
    pub lane_connect: unsafe extern "C" fn(
        host: *mut c_void,
        from: u32,
        to: u32,
        speed: f32,
        priority: i32,
    ) -> u32,
    /// Lets drivers change between two lanes that go the same way side by side (ABI 1.63). A lane
    /// has up to two beside it.
    pub lanes_beside: unsafe extern "C" fn(host: *mut c_void, a: u32, b: u32) -> bool,
    /// Takes a lane away (ABI 1.63), with the ways over junctions that led into and out of it.
    pub lane_remove: unsafe extern "C" fn(host: *mut c_void, lane: u32) -> bool,
    /// Opens a lane, or closes it to drivers not yet on it (ABI 1.63): a red light, a barrier, works.
    /// They wait at its start.
    pub lane_set_open: unsafe extern "C" fn(host: *mut c_void, lane: u32, open: bool) -> bool,
    /// Sets the speed drivers keep to on a lane (ABI 1.63), in metres a second.
    pub lane_set_speed: unsafe extern "C" fn(host: *mut c_void, lane: u32, speed: f32) -> bool,
    /// What a lane is like `distance` metres from its start (ABI 1.63). False for a lane that is not
    /// there.
    pub lane_state: unsafe extern "C" fn(
        host: *mut c_void,
        lane: u32,
        distance: f32,
        out: *mut AckeeLaneState,
    ) -> bool,
    /// The place on a lane nearest `position` (ABI 1.63), within `reach` metres, of lanes that any of
    /// `kinds` may use. Only lanes that go roughly along `heading` count, unless it is zero. False
    /// for none.
    pub lane_nearest: unsafe extern "C" fn(
        host: *mut c_void,
        position: AckeeVec3,
        heading: AckeeVec3,
        reach: f32,
        kinds: u32,
        out: *mut AckeeLanePlace,
    ) -> bool,
    /// Finds the quickest way from one place to another for any of `kinds` (ABI 1.63), round lanes
    /// that are full, and answers how many lanes it takes, 0 for no way. `out` gets as many of them
    /// as fit, in order, and `seconds` the time it takes.
    pub route_find: unsafe extern "C" fn(
        host: *mut c_void,
        from: AckeeLanePlace,
        to: AckeeLanePlace,
        kinds: u32,
        out: *mut u32,
        capacity: u32,
        seconds: *mut f32,
    ) -> u32,
    /// Has an entity drive along the lanes from `place` (ABI 1.63), with the query term
    /// `"TrafficDriver"`. It wanders, until `traffic_driver_go` or a timetable sends it somewhere.
    /// The rule `traffic` moves it each fixed step. On an entity that drives already it is put
    /// there. False for a lane that is not there, and an entity with a parent.
    pub traffic_driver_add: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        place: AckeeLanePlace,
        desc: *const AckeeTrafficDriverDesc,
    ) -> bool,
    /// Takes an entity out of the traffic and leaves it where it is (ABI 1.63).
    pub traffic_driver_remove: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Sends a driver to a place by the quickest way (ABI 1.63), off any timetable; with lane 0 it
    /// wanders. False for a lane that is not there.
    pub traffic_driver_go:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, place: AckeeLanePlace) -> bool,
    /// Makes a timetable (ABI 1.63) of 1 to 1024 stops called at one after another, round and round,
    /// and answers its number, from 1; 0 for none. Drivers leave a stop at least `headway` seconds
    /// after the one before them.
    pub timetable_add: unsafe extern "C" fn(
        host: *mut c_void,
        stops: *const AckeeTrafficStop,
        stop_count: u32,
        headway: f32,
    ) -> u32,
    /// Has a driver keep a timetable from the stop `first` on (ABI 1.63), with the query term
    /// `"ScheduledRoute"`.
    pub traffic_driver_keep: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        timetable: u32,
        first: u32,
    ) -> bool,
    /// Has drivers that are vehicles moved by the physics within `reach` metres of an active camera
    /// (ABI 1.63); by none at 0, as it starts. Further off they follow their lanes exactly.
    pub traffic_set_physics: unsafe extern "C" fn(host: *mut c_void, reach: f32) -> bool,

    // ----- ABI 1.64: building tools and players' content (ADR 0165). ---------------------------
    //
    // `ACKEE_BUILDING_MINOR`.
    /// Where something would stand if it were put down where a ray meets a surface (ABI 1.64): on
    /// the grid, on a snap point or along the surface, as `rules` ask, and what stands against it.
    /// It puts nothing there. False where the ray meets nothing.
    pub place_cast: unsafe extern "C" fn(
        host: *mut c_void,
        origin: AckeeVec3,
        direction: AckeeVec3,
        rules: *const AckeePlaceRules,
        out: *mut AckeePlacement,
    ) -> bool,
    /// Gives an entity the points others snap to, in place of those it had (ABI 1.64); none at a
    /// count of 0, and at most 64.
    pub snap_points_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        points: *const AckeeSnapPoint,
        point_count: u32,
    ) -> bool,
    /// A smooth curve through points, as places `spacing` metres apart along it, its ends included
    /// (ABI 1.64): what `road_build`, `lane_add` and the rest take. Answers how many there are, at
    /// most 65536; `out` gets as many as fit.
    pub curve_sample: unsafe extern "C" fn(
        host: *mut c_void,
        points: *const AckeeVec3,
        point_count: u32,
        spacing: f32,
        closed: bool,
        out: *mut AckeeVec3,
        capacity: u32,
    ) -> u32,
    /// Places under a round brush on any surface (ABI 1.64): about `spacing` metres apart, spread
    /// by `seed`, each with the surface's entity and normal. Answers how many there are, at most
    /// 4096; `out` gets as many as fit.
    pub surface_brush: unsafe extern "C" fn(
        host: *mut c_void,
        center: AckeeVec3,
        normal: AckeeVec3,
        radius: f32,
        spacing: f32,
        seed: u32,
        layers: u32,
        out: *mut AckeeRayHit,
        capacity: u32,
    ) -> u32,
    /// Makes an entity a gate, or changes the one it is (ABI 1.64): a box that notes which moving
    /// bodies pass it, and when. Each pass raises `gate.Pass` on it with an [`AckeeGatePass`].
    pub gate_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        desc: *const AckeeGateDesc,
    ) -> bool,
    /// Has an entity be a gate no more (ABI 1.64).
    pub gate_remove: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// How far an entity has come through a group of gates (ABI 1.64). False when it has passed
    /// none.
    pub gate_progress: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        group: u32,
        out: *mut AckeeGateProgress,
    ) -> bool,
    /// The entities that have passed gates of a group, the one that has come furthest first and the
    /// earlier first among equals (ABI 1.64). Answers how many; `out` gets as many as fit.
    pub gate_standings: unsafe extern "C" fn(
        host: *mut c_void,
        group: u32,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// Forgets an entity's passes through a group of gates, or everyone's for no entity (ABI 1.64).
    /// Whether there were any.
    pub gate_reset:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, group: u32) -> bool,
    /// Saves entities and what hangs from them as a package of the player's (ABI 1.64), in place of
    /// the one of that name: 1 to 64 of `a-z`, `0-9`, `-` and `_`, and not starting `workshop-`.
    /// Those made from a prefab are kept as that prefab with their changed properties. `details` are
    /// its `ACKEE_CONTENT_TITLE` to `ACKEE_CONTENT_DESCRIPTION`, in that order; those left off are
    /// empty. `data`, which may be null, is the game's own text to keep with it.
    pub content_save: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_length: usize,
        details: *const AckeeStr,
        detail_count: u32,
        data: *const c_char,
        data_length: usize,
        entities: *const AckeeEntity,
        entity_count: u32,
    ) -> bool,
    /// Checks a package against the rules in an asset of the game's, or only against what no
    /// package may do for an empty path (ABI 1.64). Answers how many problems there are, with one
    /// to a line in `out`; -1 where there is no such package or the rules cannot be read.
    pub content_validate: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_length: usize,
        rules: *const c_char,
        rules_length: usize,
        out: *mut c_char,
        capacity: usize,
    ) -> i32,
    /// Checks a package as `content_validate` does and, where nothing is wrong, makes its files the
    /// game's, under `user/<name>` (ABI 1.64). Its prefab is [`ACKEE_CONTENT_PREFAB`].
    pub content_use: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_length: usize,
        rules: *const c_char,
        rules_length: usize,
    ) -> bool,
    /// Takes a package's files away again (ABI 1.64). What was spawned from it stays.
    pub content_release:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, name_length: usize) -> bool,
    /// Deletes a package of the player's for good (ABI 1.64); one from the Workshop goes with
    /// `workshop_subscribe`.
    pub content_delete:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, name_length: usize) -> bool,
    /// Looks for packages, the player's and those the Workshop installed, and answers how many
    /// there are (ABI 1.64).
    pub content_count: unsafe extern "C" fn(host: *mut c_void) -> u32,
    /// The name of a package `content_count` found, in the order of their names (ABI 1.64). One
    /// from the Workshop is `workshop-<item>`. Writes and answers as `entity_name` does.
    pub content_name: unsafe extern "C" fn(
        host: *mut c_void,
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// One of `ACKEE_CONTENT_*` of a package (ABI 1.64), empty where there is none. Writes and
    /// answers as `entity_name` does.
    pub content_text: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_length: usize,
        field: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Publishes a package of the player's to the store's Workshop (ABI 1.64), as a new item at
    /// `item` 0 or a newer version of the player's own, with a note of what changed. Whether the
    /// store took it on: `workshop_status` says how it goes.
    pub workshop_publish: unsafe extern "C" fn(
        host: *mut c_void,
        name: *const c_char,
        name_length: usize,
        item: u64,
        visibility: u32,
        note: *const c_char,
        note_length: usize,
    ) -> bool,
    /// How the last publishing goes (ABI 1.64). False without a Workshop.
    pub workshop_status:
        unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeWorkshopStatus) -> bool,
    /// Subscribes the player to an item, which the store then fetches and keeps up to date, or ends
    /// that (ABI 1.64). Whether the store took it on.
    pub workshop_subscribe: unsafe extern "C" fn(host: *mut c_void, item: u64, on: bool) -> bool,
    /// The items the player subscribes to (ABI 1.64). Answers how many; `out` gets as many as fit.
    pub workshop_items:
        unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeWorkshopItem, capacity: u32) -> u32,
    /// Opens an item's page in the store's overlay, or the game's whole Workshop at 0 (ABI 1.64),
    /// where the player finds, rates and reports items. Whether there was an overlay to open.
    pub workshop_open: unsafe extern "C" fn(host: *mut c_void, item: u64) -> bool,

    // ----- ABI 1.65: networks of roads (ADR 0166). ---------------------------------------------
    //
    // `ACKEE_ROAD_NETWORKS_MINOR`.
    /// Lays a network of roads from a `*.roads.ron` of the game's (ABI 1.65) and answers its entity,
    /// which has the query term `RoadNetwork`; despawning it takes the network away. Its lanes are
    /// there at once. Its roads and junctions are built within `reach` metres of a streaming source,
    /// or all of them at 0. Zeroed where the file cannot be used, with the reason in the log.
    pub road_network_load: unsafe extern "C" fn(
        host: *mut c_void,
        file: *const c_char,
        file_length: usize,
        reach: f32,
    ) -> AckeeEntity,
    /// A network's roads, in the file's order (ABI 1.65). Answers how many; `out` gets as many as
    /// fit.
    pub road_network_roads: unsafe extern "C" fn(
        host: *mut c_void,
        network: AckeeEntity,
        out: *mut AckeeNetworkRoad,
        capacity: u32,
    ) -> u32,
    /// A network's nodes, in the file's order (ABI 1.65). Answers how many; `out` gets as many as
    /// fit.
    pub road_network_nodes: unsafe extern "C" fn(
        host: *mut c_void,
        network: AckeeEntity,
        out: *mut AckeeNetworkNode,
        capacity: u32,
    ) -> u32,
    /// The line of a road of a network, by the file's id, `offset` metres to the right of its middle
    /// on its surface, from its first node's end (ABI 1.65): what a map draws. It is there whether
    /// the road is built or not. Answers how many points; `out` gets as many as fit.
    pub road_network_line: unsafe extern "C" fn(
        host: *mut c_void,
        network: AckeeEntity,
        road: u32,
        offset: f32,
        out: *mut AckeeVec3,
        capacity: u32,
    ) -> u32,
    /// The lanes of a road of a network, by the file's id: those from its first node to its second,
    /// then those back, each from the inside out (ABI 1.65). Answers how many; `out` gets as many as
    /// fit.
    pub road_network_lanes: unsafe extern "C" fn(
        host: *mut c_void,
        network: AckeeEntity,
        road: u32,
        out: *mut u32,
        capacity: u32,
    ) -> u32,

    // ----- ABI 1.66: vehicle dynamics, driving lines, drivers and dents (ADR 0167). -------------
    //
    // `ACKEE_DYNAMICS_MINOR`.
    /// Sets what a vehicle with `dynamics` is asked to do from the next physics step, clutch and gears
    /// too (ABI 1.66); it takes the place of [`AckeeApi::vehicle_set_input`]. Whether it is a vehicle.
    pub vehicle_set_controls: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        controls: *const AckeeVehicleControls,
    ) -> bool,
    /// Sets how many steps a vehicle with `dynamics` is solved in to each step of the physics (ABI 1.66):
    /// 1 to as many as make 1000 a second. Whether it is such a vehicle.
    pub vehicle_set_substeps:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, substeps: u32) -> bool,
    /// Puts a new tyre from a `*.tyre.ron` on a wheel, or on all of them at `ACKEE_ALL_WHEELS`
    /// (ABI 1.66); an ordinary one for an empty name. False, with the reason in the log, where the file
    /// cannot be used.
    pub vehicle_set_tyre: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        wheel: u32,
        file: *const c_char,
        file_length: usize,
    ) -> bool,
    /// A wheel's tyre and brake as the last physics step left them (ABI 1.66).
    pub vehicle_tyre: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        wheel: u32,
        out: *mut AckeeVehicleTyre,
    ) -> bool,
    /// Sets how warm, how worn and how hard blown up a wheel's tyre is, or all of them at
    /// `ACKEE_ALL_WHEELS`, from the next physics step (ABI 1.66).
    pub vehicle_tyre_set_condition: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        wheel: u32,
        condition: *const AckeeTyreCondition,
    ) -> bool,
    /// The newton-metres that turn the steering wheel to the right (ABI 1.66), which a game gives to
    /// whatever its player steers with. 0 for what is no vehicle with `dynamics`.
    pub vehicle_steering_force: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> f32,
    /// Sets the angle of a wing or flap of a vehicle with `dynamics`, in degrees and within its limits
    /// (ABI 1.66). Whether there is one with that number.
    pub vehicle_set_aero_surface: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        surface: u32,
        degrees: f32,
    ) -> bool,
    /// Finds the quickest way along a route and gives it to an entity (ABI 1.66), which has the query
    /// term `DrivingLine` from then on. `points` are the middle of the route, the last joined to the
    /// first where `closed`. Whether they make one: two points or more, a little apart.
    pub driving_line_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        points: *const AckeeRoutePoint,
        count: u32,
        closed: bool,
        pace: *const AckeeLinePace,
    ) -> bool,
    /// The place so many metres along an entity's driving line, round and round a closed one (ABI 1.66).
    pub driving_line_at: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        distance: f32,
        out: *mut AckeeLinePlace,
    ) -> bool,
    /// How far along an entity's driving line a point is, and how far to its right (ABI 1.66). `near`
    /// is where it was last, so that a line that crosses itself is not mistaken; below 0 for the whole
    /// line.
    pub driving_line_nearest: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        position: AckeeVec3,
        near: f32,
        out: *mut AckeeLineNearest,
    ) -> bool,
    /// Has somebody drive a vehicle along the driving line of `line` from the next physics step
    /// (ABI 1.66). The vehicle has the query term `DriverAgent` while they do. Whether both are there.
    pub driver_agent_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        line: AckeeEntity,
        style: *const AckeeDriverStyle,
    ) -> bool,
    /// Takes the driver of a vehicle away, and lets go of the pedals (ABI 1.66). Whether it had one.
    pub driver_agent_remove: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Lets an entity be dented by what it hits (ABI 1.66); it has the query term `DeformableMesh` from
    /// then on. Its collider keeps its shape.
    pub deformable_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        desc: *const AckeeDeformableDesc,
    ) -> bool,
    /// Makes an entity below a deformable one a part that dents with it and comes off, or breaks
    /// (ABI 1.66). Whether it is below one that is.
    pub deformable_add_part: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        part: AckeeEntity,
        desc: *const AckeeDeformPartDesc,
    ) -> bool,
    /// Dents a deformable entity at a place in the world, `push` metres its way, within `radius`
    /// (ABI 1.66).
    pub deform_dent: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        position: AckeeVec3,
        push: AckeeVec3,
        radius: f32,
    ) -> bool,
    /// Takes the dents out of a deformable entity and puts back the parts that are still in the world
    /// (ABI 1.66). Whether it is one.
    pub deform_repair: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Takes a part off at once, as an impact would (ABI 1.66). Whether it was one that was on.
    pub deform_part_off: unsafe extern "C" fn(host: *mut c_void, part: AckeeEntity) -> bool,

    // ----- ABI 1.67: things built from parts, and liveries (ADR 0168). ---------------------------
    //
    // `ACKEE_ASSEMBLY_MINOR`.
    /// Puts a new part from a `*.part.ron` at a place of an entity's assembly, in place of the one
    /// there (ABI 1.67). The first part's place is the empty name, and a part there makes an
    /// assembly of an entity that is none. What was on the old part stays where the new one has
    /// such a place for it. One of `ACKEE_FIT_*`.
    pub assembly_fit: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        place: *const c_char,
        place_length: usize,
        part: *const c_char,
        part_length: usize,
    ) -> u32,
    /// Takes a part off, with what is on it; all of them for the empty name (ABI 1.67). Whether
    /// there was one.
    pub assembly_take: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        place: *const c_char,
        place_length: usize,
    ) -> bool,
    /// How many places an entity's assembly has, taken and free (ABI 1.67).
    pub assembly_place_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// The name of a place, in the order of their names: those of the places it is under with `/`
    /// between, as in `engine/turbo` (ABI 1.67). Writes and answers as `entity_name` does.
    pub assembly_place_name: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// A place of an assembly and what is on it (ABI 1.67). False where there is no such place.
    pub assembly_place: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        place: *const c_char,
        place_length: usize,
        out: *mut AckeeAssemblyPlace,
    ) -> bool,
    /// One of `ACKEE_PLACE_*` of a place, empty where there is none (ABI 1.67). Writes and answers
    /// as `entity_name` does.
    pub assembly_place_text: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        place: *const c_char,
        place_length: usize,
        field: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Sets how worn a part is, 0 to 1, and whether it has failed (ABI 1.67). Whether there is one.
    pub assembly_set_wear: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        place: *const c_char,
        place_length: usize,
        wear: f32,
        failed: bool,
    ) -> bool,
    /// One of the numbers an assembly comes to, by its name (ABI 1.67). False where it has none of
    /// it.
    pub assembly_value: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        name_length: usize,
        out: *mut AckeeAssemblyValue,
    ) -> bool,
    /// How many numbers an assembly comes to (ABI 1.67).
    pub assembly_value_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// The name of one of an assembly's numbers, in the order of their names (ABI 1.67). Writes and
    /// answers as `entity_name` does.
    pub assembly_value_name: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Tunes one of an assembly's numbers, within what its parts let it be (ABI 1.67). False where
    /// none of them does.
    pub assembly_tune: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        name_length: usize,
        value: f32,
    ) -> bool,
    /// Tunes one of an assembly's curves to points with rising x, within what its parts let it be
    /// (ABI 1.67). False where none of them does.
    pub assembly_tune_curve: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        name_length: usize,
        points: *const AckeeVec2,
        count: u32,
    ) -> bool,
    /// Gives a number or a curve back to the parts, or all of them for an empty name (ABI 1.67).
    /// Whether any was tuned.
    pub assembly_untune: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        name_length: usize,
    ) -> bool,
    /// Holds an assembly against the limits in a `*.limits.ron` of the game's, or only against what
    /// it must be anyway for an empty path (ABI 1.67). Answers how many things are wrong, with one
    /// to a line in `out`, each after its place; -1 for no assembly and for limits that cannot be
    /// read.
    pub assembly_validate: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        limits: *const c_char,
        limits_length: usize,
        out: *mut c_char,
        capacity: usize,
    ) -> i32,
    /// What an assembly would do, without a world: as many points of a curve as `out` has room for,
    /// 4096 at most, evenly from `from` to `to` (ABI 1.67). `what` is `engine.torque`,
    /// `engine.power`, `engine.boost`, `engine.knock` or `engine.fuel` by revolutions a minute;
    /// `vehicle.force`, `vehicle.drag`, `vehicle.down_front` or `vehicle.down_rear`, newtons by
    /// metres a second; or one of its own curves. Answers how many, and 0 where it has none such.
    pub assembly_sample: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        what: *const c_char,
        what_length: usize,
        input: *const AckeeAssemblyInput,
        out: *mut AckeeVec2,
        capacity: u32,
    ) -> u32,
    /// An assembly as the text of a `*.assembly.ron`: one of `ACKEE_ASSEMBLY_*` (ABI 1.67). Writes
    /// and answers as `entity_name` does.
    pub assembly_export: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        what: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Builds on an entity what a text of `assembly_export` says (ABI 1.67). Tuning alone is given
    /// to what is on it. It is not held against any limits: `assembly_validate` is for that.
    pub assembly_import: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        text: *const c_char,
        text_length: usize,
    ) -> bool,
    /// Builds on an entity what a `*.assembly.ron` of the game's says (ABI 1.67). False, with the
    /// reason in the log, where the file cannot be used.
    pub assembly_load: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        file: *const c_char,
        file_length: usize,
    ) -> bool,
    /// Names what an assembly is: the same parts tuned the same give the same number, however worn
    /// they are (ABI 1.67). 0 for none.
    pub assembly_hash: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u64,
    /// Paints an entity's mesh as a `*.livery.ron` of the game's says (ABI 1.67). False, with the
    /// reason in the log, where the file cannot be used.
    pub livery_load: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        file: *const c_char,
        file_length: usize,
    ) -> bool,
    /// Sets what an entity's mesh is painted with under its layers (ABI 1.67).
    pub livery_set_paint: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        paint: *const AckeePaint,
    ) -> bool,
    /// Changes a layer of an entity's livery, or puts one over the others at the number after the
    /// last (ABI 1.67). `image` is a picture of the game's; a plain shape for an empty name.
    pub livery_layer_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        index: u32,
        layer: *const AckeeLiveryLayer,
        image: *const c_char,
        image_length: usize,
    ) -> bool,
    /// A layer of an entity's livery (ABI 1.67). False where there is none.
    pub livery_layer: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        index: u32,
        out: *mut AckeeLiveryLayer,
    ) -> bool,
    /// The picture of a layer (ABI 1.67). Writes and answers as `entity_name` does.
    pub livery_layer_image: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Takes a layer off (ABI 1.67). Whether there was one.
    pub livery_layer_remove:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, index: u32) -> bool,
    /// How many layers an entity's livery has (ABI 1.67).
    pub livery_layer_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// An entity's livery as the text of a `*.livery.ron` (ABI 1.67). Writes and answers as
    /// `entity_name` does.
    pub livery_export: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// Paints an entity's mesh as a text of `livery_export` says (ABI 1.67).
    pub livery_import: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        text: *const c_char,
        text_length: usize,
    ) -> bool,
    /// Gives an entity's mesh its own materials back (ABI 1.67). Whether it had a livery.
    pub livery_remove: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
}

/// What a vehicle is asked to do ([`AckeeApi::vehicle_set_controls`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleControls {
    /// -1 to 1. Below 0 it brakes, and then drives backwards, where no gear is asked for.
    pub throttle: f32,
    /// 0 to 1.
    pub brake: f32,
    /// -1 (left) to 1 (right).
    pub steer: f32,
    pub handbrake: f32,
    /// How far down the clutch is, 0 to 1. Only a manual gearbox needs it.
    pub clutch: f32,
    /// -1 is reverse, 0 neutral; `ACKEE_GEAR_ANY` leaves it to the gearbox.
    pub gear: i32,
}

/// A wheel's tyre and brake ([`AckeeApi::vehicle_tyre`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleTyre {
    /// Degrees Celsius of its tread, its body and its brake.
    pub tread: f32,
    pub body: f32,
    pub brake: f32,
    /// Kilopascals now, and when cold.
    pub pressure: f32,
    pub cold_pressure: f32,
    /// From 0, new, to 1.
    pub wear: f32,
    /// The share of its grip it has, with the ground it is on.
    pub grip: f32,
    /// Newtons on it, and that the ground pushes it with forwards and to its right.
    pub load: f32,
    pub along: f32,
    pub across: f32,
    /// How much faster than the ground it turns, as a share, and the radians it slides to the right.
    pub slip: f32,
    pub slip_angle: f32,
    /// How far along its curve it is: it holds the most at about 2, and slides past that.
    pub slide: f32,
    /// Radians a second.
    pub spin: f32,
    /// How badly the wheel is bent, 0 to 1.
    pub harm: f32,
}

/// How a tyre is ([`AckeeApi::vehicle_tyre_set_condition`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTyreCondition {
    /// Kilopascals when cold.
    pub pressure: f32,
    /// Degrees Celsius.
    pub tread: f32,
    pub body: f32,
    /// 0 to 1.
    pub wear: f32,
}

/// A vehicle's drive as a query's column holds it: the term `Drivetrain` (ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDrivetrainData {
    /// `ACKEE_GEARBOX_*`. A system's to write; the rest is the engine's.
    pub gearbox: u32,
    pub gear: i32,
    /// The gear it is going into, and the seconds until it is there.
    pub next_gear: i32,
    pub shifting: f32,
    /// Revolutions a minute.
    pub rpm: f32,
    /// 0 to 1: what the engine has of the throttle, and how much of it the clutch holds.
    pub throttle: f32,
    pub clutch: f32,
    /// Newton-metres through the clutch.
    pub torque: f32,
}

/// What helps whoever drives, as a query's column holds it: the term `VehicleAids` (ABI 1.66). All of
/// it is a system's to write.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleAidsData {
    /// Shares, 0 without it.
    pub traction: f32,
    pub antilock: f32,
    pub stability: f32,
    /// How much faster or slower than the ground a wheel may turn, as a share.
    pub traction_slip: f32,
    pub brake_slip: f32,
}

/// How badly a vehicle is harmed, each 0 to 1, as a query's column holds it: the term `VehicleDamage`
/// (ABI 1.66). A system may write it: 0 is a repair.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleDamageData {
    /// The worst of its wheels; written, all of them are as bad.
    pub suspension: f32,
    pub aero: f32,
    pub engine: f32,
    pub gearbox: f32,
}

/// The data of `vehicle.Damaged`, raised on the vehicle (ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleDamaged {
    /// Where it was hit, in the world.
    pub point: AckeeVec3,
    /// How much that changed its speed by, metres a second, and how bad it was, 0 to 1.
    pub change: f32,
    pub harm: f32,
}

/// A place on the middle of a route ([`AckeeApi::driving_line_set`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoutePoint {
    pub position: AckeeVec3,
    /// Metres to its edges.
    pub left: f32,
    pub right: f32,
    /// Radians its right side is turned up.
    pub bank: f32,
}

/// What is to drive a line ([`AckeeApi::driving_line_set`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLinePace {
    /// The share of its weight a vehicle holds across, and how much more for each square metre a
    /// second squared of speed.
    pub grip: f32,
    pub grip_by_speed: f32,
    /// Metres a second squared it speeds up by from rest, and brakes by.
    pub accelerate: f32,
    pub brake: f32,
    /// Metres a second at most.
    pub top: f32,
    /// Metres it keeps from the edges: half its width and a little.
    pub margin: f32,
}

/// A place on a driving line ([`AckeeApi::driving_line_at`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLinePlace {
    pub position: AckeeVec3,
    /// The way it goes.
    pub heading: AckeeVec3,
    /// Metres along the line.
    pub distance: f32,
    /// One over the radius it bends with, below 0 to the left.
    pub bend: f32,
    /// Metres a second, and metres a second squared it speeds up by there; below 0 it brakes.
    pub speed: f32,
    pub gains: f32,
    /// Metres to the route's edges.
    pub left: f32,
    pub right: f32,
}

/// Where a point is by a driving line ([`AckeeApi::driving_line_nearest`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLineNearest {
    /// Metres along it, and to its right.
    pub distance: f32,
    pub offset: f32,
}

/// A driving line as a query's column holds it: the term `DrivingLine` (ABI 1.66). All of it is the
/// engine's.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDrivingLineData {
    /// Metres, and the seconds it takes at the line's speeds.
    pub length: f32,
    pub seconds: f32,
    /// Metres a second in its slowest place.
    pub slowest: f32,
    pub places: u32,
    /// 1 where its end is its beginning.
    pub closed: u32,
}

/// How somebody drives ([`AckeeApi::driver_agent_set`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDriverStyle {
    /// 1 drives as fast as the line says, 0 a fifth slower and less near it.
    pub skill: f32,
    /// How close behind and beside others they go, 0 to 1.
    pub aggression: f32,
    /// How often and how badly they go wrong, 0 to 1.
    pub mistakes: f32,
    /// Times the line's speeds.
    pub pace: f32,
    /// What makes their mistakes theirs.
    pub seed: u32,
}

/// Somebody driving, as a query's column holds it: the term `DriverAgent` (ABI 1.66). Where they have
/// come to is the engine's; the rest is a system's to write.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDriverAgentData {
    /// The entity with the line.
    pub line: AckeeEntity,
    /// As [`AckeeDriverStyle`] has them.
    pub skill: f32,
    pub aggression: f32,
    pub mistakes: f32,
    pub pace: f32,
    pub seed: u32,
    /// Metres along the line and to its right, and the rounds made of a closed one.
    pub distance: f32,
    pub offset: f32,
    pub rounds: u32,
}

/// How an entity dents ([`AckeeApi::deformable_set`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDeformableDesc {
    /// The change of speed an impact does nothing below, metres a second.
    pub harmless: f32,
    /// Metres it gives for each metre a second past that.
    pub give: f32,
    /// How far about an impact it is dented, and how deep at most, metres.
    pub radius: f32,
    pub deepest: f32,
}

/// A part of a deformable entity ([`AckeeApi::deformable_add_part`], ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDeformPartDesc {
    /// The changes of speed past the harmless one, added up, that it takes near it; any number at 0.
    pub holds: f32,
    /// 1 for one that breaks and is seen no more; else it comes off as a body.
    pub glass: u32,
    /// Half the size of that body, and its mass in kilograms. A part with a collider keeps that.
    pub half_extents: AckeeVec3,
    pub mass: f32,
}

/// A deformable entity as a query's column holds it: the term `DeformableMesh` (ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDeformableData {
    /// As [`AckeeDeformableDesc`] has them. A system's to write; the rest is the engine's.
    pub harmless: f32,
    pub give: f32,
    pub radius: f32,
    pub deepest: f32,
    /// The depth of its deepest dent as a share of `deepest`.
    pub damage: f32,
    pub dents: u32,
    /// The parts that came off or broke.
    pub parts_off: u32,
}

/// The data of `deform.Dent`, raised on what was dented (ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDeformDent {
    /// Where, in the world.
    pub point: AckeeVec3,
    /// How much it changed the speed by, metres a second, and how deep the dent is, metres.
    pub change: f32,
    pub depth: f32,
    /// What it hit.
    pub other: AckeeEntity,
}

/// A place on an assembly, and what is on it (ABI 1.67, [`AckeeApi::assembly_place`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeAssemblyPlace {
    /// The entity its part is drawn with; none without one.
    pub model: AckeeEntity,
    /// Where it is in the assembly's space: metres and a rotation.
    pub position: AckeeVec3,
    pub rotation: AckeeQuat,
    /// The assembly is not whole without a part here. 1 or 0.
    pub needed: u32,
    /// There is one, and whether it has failed. 1 or 0.
    pub taken: u32,
    /// 1 or 0.
    pub failed: u32,
    /// From 0, new, to 1, and its kilograms.
    pub wear: f32,
    pub mass: f32,
}

/// One of an assembly's numbers (ABI 1.67, [`AckeeApi::assembly_value`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeAssemblyValue {
    pub value: f32,
    /// Between what it may be tuned, where it may.
    pub least: f32,
    pub most: f32,
    /// A part lets it be tuned, and it is. 1 or 0.
    pub tunable: u32,
    /// 1 or 0.
    pub tuned: u32,
}

/// Under what an assembly is asked what it would do (ABI 1.67, [`AckeeApi::assembly_sample`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeAssemblyInput {
    /// The first and the last x of the curve.
    pub from: f32,
    pub to: f32,
    /// 0 to 1.
    pub throttle: f32,
    /// Degrees Celsius of its engine, and of the air.
    pub heat: f32,
    pub air: f32,
    /// For what a vehicle does: which gear it is in, and the best one at 0.
    pub gear: u32,
}

/// What a livery paints a mesh with before its layers (ABI 1.67, [`AckeeApi::livery_set_paint`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeePaint {
    /// Linear red, green and blue.
    pub color: AckeeVec3,
    /// 0 to 1, as a material has them.
    pub metallic: f32,
    pub roughness: f32,
    /// A layer of lacquer over it, 0 to 1.
    pub clearcoat: f32,
}

/// One decal of a livery (ABI 1.67, [`AckeeApi::livery_layer_set`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLiveryLayer {
    /// The middle of it: metres in the mesh's space, or texture coordinates for a flat one.
    pub at: AckeeVec3,
    /// Euler degrees, as a scene has them; a flat one turns by the last. It is put onto what faces
    /// its +Z.
    pub rotation: AckeeVec3,
    /// Its width, its height and how deep it reaches.
    pub size: AckeeVec3,
    /// Linear, over its picture's own, and how much it covers.
    pub color: AckeeColor,
    /// One of `ACKEE_LAYER_*`.
    pub way: u32,
    /// Round, where it has no picture. 1 or 0.
    pub disc: u32,
}

/// What is built on an entity as a query's column holds it: the term `Assembly` (ABI 1.67), on
/// entities of `assembly_fit` and a scene's `assembly`. The engine's to write.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeAssemblyData {
    /// Kilograms of its parts, and where they are in its own space, metres.
    pub mass: f32,
    pub centre: AckeeVec3,
    /// The parts on it, and those of them that have failed.
    pub parts: u32,
    pub failed: u32,
    /// How worn the most worn of them is, 0 to 1.
    pub wear: f32,
}

/// The engine that an entity's parts make as a query's column holds it: the term `EngineModel` (ABI
/// 1.67). On an entity without a `vehicle` a system writes `rpm` and `throttle`; the rest is the
/// engine's.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeEngineModelData {
    /// Revolutions a minute, and the throttle from 0 to 1.
    pub rpm: f32,
    pub throttle: f32,
    /// Degrees Celsius. A system may write it.
    pub heat: f32,
    /// Newton-metres and watts at the crank.
    pub torque: f32,
    pub power: f32,
    /// Bar over the air about it.
    pub boost: f32,
    /// Air to fuel against what burns all of both: below 1 is rich.
    pub mixture: f32,
    /// Octane the fuel is short of; below 0 there is some to spare.
    pub knock: f32,
    /// Kilograms of fuel a second.
    pub fuel: f32,
}

/// How a vehicle with `dynamics` is set up, in real units as a query's column holds it: the term
/// `VehicleSetup` (ABI 1.67). A system may write all of it. Of a vehicle built from parts, only
/// what they let be tuned takes, within their bounds.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleSetupData {
    /// Kilopascals when cold, at the first axle and at those behind it; 0 is the tyre's own.
    pub front_pressure: f32,
    pub rear_pressure: f32,
    /// Degrees the wheels lean, tops inwards below 0.
    pub front_camber: f32,
    pub rear_camber: f32,
    /// Degrees each wheel points inwards.
    pub front_toe: f32,
    pub rear_toe: f32,
    /// Newtons a metre at each wheel.
    pub front_spring: f32,
    pub rear_spring: f32,
    /// Newton-seconds a metre, pressed together and drawn apart.
    pub front_bump: f32,
    pub rear_bump: f32,
    pub front_rebound: f32,
    pub rear_rebound: f32,
    /// The anti-roll bars, newtons a metre.
    pub front_bar: f32,
    pub rear_bar: f32,
    /// Metres the springs stand higher.
    pub front_ride_height: f32,
    pub rear_ride_height: f32,
    /// Newton-metres a limited differential holds at rest.
    pub front_preload: f32,
    pub rear_preload: f32,
    /// The ratio after the gearbox, and those of its gears; 0 for one it has not.
    pub final_drive: f32,
    pub gear1: f32,
    pub gear2: f32,
    pub gear3: f32,
    pub gear4: f32,
    pub gear5: f32,
    pub gear6: f32,
    pub gear7: f32,
    pub gear8: f32,
    /// Newton-metres of all the brakes together, and the share of them at the front.
    pub brake_torque: f32,
    pub brake_bias: f32,
    /// How many times further the steering wheel turns than the road wheels.
    pub steer_ratio: f32,
    /// Degrees of its first wing or flap and of its second.
    pub wing1: f32,
    pub wing2: f32,
}

/// The data of `parts.Failed`, raised on the assembly (ABI 1.67).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeePartFailed {
    /// Which of its places the part is at, as `assembly_place_name` counts them.
    pub place: u32,
}

/// The data of `deform.PartOff`, raised on the entity the part was on (ABI 1.66).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDeformPartOff {
    pub part: AckeeEntity,
    /// 1 where it broke, 0 where it came off.
    pub broken: u32,
}

/// A network of roads as a query's column holds it: the term `RoadNetwork` (ABI 1.65).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoadNetworkData {
    /// Metres from a streaming source within which its roads are built; everywhere at 0. A system's
    /// to write; the rest is the engine's.
    pub reach: f32,
    /// Metres of all its roads together.
    pub length: f32,
    pub roads: u32,
    pub junctions: u32,
    pub lanes: u32,
    /// The roads and junctions that are built now.
    pub built: u32,
}

/// A road of a network ([`AckeeApi::road_network_roads`], ABI 1.65).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeNetworkRoad {
    /// Its id in the file, and its nodes'.
    pub id: u32,
    pub from: u32,
    pub to: u32,
    /// What its style says a map draws it as.
    pub map: u32,
    pub length: f32,
    pub width: f32,
    /// As it stands, with the query term `Road`; zeroed while it is not built.
    pub road: AckeeEntity,
}

/// A node of a network ([`AckeeApi::road_network_nodes`], ABI 1.65).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeNetworkNode {
    pub position: AckeeVec3,
    /// Metres from it that its roads stop short.
    pub radius: f32,
    /// Its id in the file.
    pub id: u32,
    /// How many roads meet there.
    pub roads: u32,
    /// The junction, with the query term `RoadJunction`; zeroed while there is none built.
    pub junction: AckeeEntity,
}

/// How [`AckeeApi::place_cast`] puts something down (ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeePlaceRules {
    /// `size_of::<AckeePlaceRules>()`.
    pub struct_size: u32,
    /// `ACKEE_PLACE_ALIGN`.
    pub flags: u32,
    /// What is not seen: the thing being placed. Zeroed for nothing.
    pub exclude: AckeeEntity,
    /// The collision layers it may stand on; all at 0.
    pub layers: u32,
    /// How far the ray goes; a kilometre at 0.
    pub max_distance: f32,
    /// Metres between the grid's lines along each axis, free along one at 0.
    pub grid: AckeeVec3,
    /// Where lines cross.
    pub grid_origin: AckeeVec3,
    /// How it is turned about its up, in radians, rounded to whole `yaw_step`s where that is not 0.
    pub yaw: f32,
    pub yaw_step: f32,
    /// Half the size of the box it takes up, which stands on its origin; not checked at 0.
    pub half_extents: AckeeVec3,
    /// Metres it stands off the surface.
    pub offset: f32,
    /// The steepest surface it takes, in radians; any at 0.
    pub max_slope: f32,
    /// How near a snap point draws it there; none do at 0.
    pub snap_radius: f32,
    /// The kinds of snap point that do; all at 0.
    pub snap_kinds: u32,
}

/// What [`AckeeApi::place_cast`] answers (ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeePlacement {
    pub transform: AckeeTransform,
    /// The surface's normal there.
    pub normal: AckeeVec3,
    /// How steep it is, in radians: 0 for a floor.
    pub slope: f32,
    /// What it would stand on.
    pub surface: AckeeEntity,
    /// Whose snap point it is on, and which; zeroed for none.
    pub snapped: AckeeEntity,
    pub snap_index: u32,
    /// `ACKEE_PLACED_*`. It can stand there when none past `ACKEE_PLACED_ON_POINT` is set.
    pub flags: u32,
}

/// A place on an entity that others snap to (ABI 1.64), in its own space.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeSnapPoint {
    pub position: AckeeVec3,
    /// The way out of the entity there: what snaps to it faces that way.
    pub direction: AckeeVec3,
    /// Bits with the game's own meaning, one at least.
    pub kinds: u32,
}

/// A gate ([`AckeeApi::gate_set`], ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeGateDesc {
    /// `size_of::<AckeeGateDesc>()`.
    pub struct_size: u32,
    /// Half the size of its box, about the entity's origin.
    pub half_extents: AckeeVec3,
    /// The gates that belong together, as the game numbers them.
    pub group: u32,
    /// Its place among them. Gates of the same place are ways round each other: one will do.
    pub order: u32,
    /// `ACKEE_GATE_ONE_WAY`.
    pub flags: u32,
    /// The collision layers of the bodies it notes; all at 0.
    pub layers: u32,
}

/// A gate as a query's column holds it: the term `Gate` (ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeGateData {
    pub half_extents: AckeeVec3,
    pub group: u32,
    pub order: u32,
    pub flags: u32,
    pub layers: u32,
    /// How often it was passed. The engine's to write, as is the last to pass.
    pub passes: u32,
    pub last: AckeeEntity,
}

/// The data of `gate.Pass`, raised on the gate (ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeGatePass {
    /// What passed it.
    pub entity: AckeeEntity,
    /// When, in seconds of fixed steps since the game began, to a part of a step.
    pub seconds: f64,
    pub group: u32,
    pub order: u32,
    /// `ACKEE_GATE_BACKWARDS`, `ACKEE_GATE_IN_ORDER` and `ACKEE_GATE_ROUND`.
    pub flags: u32,
    /// The rounds it has made, this one included.
    pub rounds: u32,
}

/// How far an entity has come through a group of gates ([`AckeeApi::gate_progress`], ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeGateProgress {
    /// The order of the gate that comes next.
    pub next: u32,
    /// Gates passed in order, all rounds together.
    pub passed: u32,
    /// Times it came back to the first gate by way of all the others.
    pub rounds: u32,
    /// Gates passed out of order.
    pub out_of_order: u32,
    /// When it began this round and passed its last gate in order, as [`AckeeGatePass::seconds`].
    pub round_started: f64,
    pub last_seconds: f64,
    /// Seconds its last round and its quickest took; 0 before it has made one.
    pub last_round: f32,
    pub best_round: f32,
}

/// How publishing goes ([`AckeeApi::workshop_status`], ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AckeeWorkshopStatus {
    /// `ACKEE_WORKSHOP_IDLE` to `ACKEE_WORKSHOP_NEEDS_AGREEMENT`.
    pub state: u32,
    pub _reserved: u32,
    /// The item, once the store has given it a number.
    pub item: u64,
    pub bytes_sent: u64,
    pub bytes: u64,
}

/// An item the player subscribes to ([`AckeeApi::workshop_items`], ABI 1.64).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AckeeWorkshopItem {
    pub item: u64,
    /// `ACKEE_WORKSHOP_INSTALLED` and `ACKEE_WORKSHOP_FETCHING`.
    pub flags: u32,
    pub _reserved: u32,
}

/// One thing that fired a triggered system ([`AckeeApi::system_event`], ABI 1.58).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeSystemEvent {
    /// The entity it happened to, which may be gone by now (always, for a despawn); zeroed for
    /// an event of the whole world.
    pub entity: AckeeEntity,
    /// The data the event was sent with: `data_size` bytes, not aligned, valid until the system's
    /// `run` returns. Null for none.
    pub data: *const c_void,
    pub data_size: u32,
    pub _reserved: u32,
}

/// The data of the engine's `physics.CollisionBegin`, `physics.CollisionEnd`,
/// `physics.TriggerEnter`, `physics.TriggerExit` and `physics.JointBroken` events (ABI 1.58),
/// raised on each of the two entities.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeePhysicsEventData {
    /// The other entity; zeroed for a joint to the world.
    pub other: AckeeEntity,
}

/// The data of the engine's `physics.ContactForce` event (ABI 1.58), raised on each of the two
/// entities.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeContactForceEventData {
    pub other: AckeeEntity,
    /// The sum of the contact forces' magnitudes, in newtons.
    pub magnitude: f32,
    /// The force that pushes this entity.
    pub force: AckeeVec3,
}

/// The data of the engine's `net.` events (ABI 1.58), which are raised on the whole world.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeNetEventData {
    /// The client; for `net.ClientRejoined`, the id it has now.
    pub client: u32,
    /// For `net.ClientRejoined`, the id it had before; 0 otherwise.
    pub previous: u32,
}

/// An engine component's schema ([`AckeeApi::component_schema`], ABI 1.57).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeComponentSchema {
    /// The size of one value, as a query column holds it.
    pub size: u32,
    /// Its layout's version: 1 for every component published so far.
    pub version: u32,
    pub field_count: u32,
    /// `ACKEE_COMPONENT_*` flags.
    pub flags: u32,
}

/// One field of an engine component ([`AckeeApi::component_field`], ABI 1.57).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeComponentField {
    /// An `ACKEE_PROPERTY_*` constant: `F32`, `U32`, `VEC2`, `VEC3`, `QUAT` or `ENTITY`. Flags
    /// stored as `U32` are 0 or 1.
    pub type_: u32,
    /// Byte offset from the start of the value.
    pub offset: u32,
}

/// A rigid body's velocity as a query column holds it (ABI 1.57): the query term `"Velocity"`.
/// The engine copies it out of the physics after every step and back in before the next, so a
/// system's write moves the body. Bodies without a `RigidBody` have none.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVelocityData {
    /// Metres per second.
    pub linear: AckeeVec3,
    /// Radians per second about each world axis.
    pub angular: AckeeVec3,
}

/// A tunnel as a query column holds it (ABI 1.60): the query term `"Tunnel"`, on the entity
/// `terrain_tunnel_create` answers. Writing `radius` builds it again at that radius, where there
/// is a hill to hold it; the other fields are the engine's to write.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTunnelData {
    /// Half its width, in metres.
    pub radius: f32,
    /// Its height in the middle, in metres.
    pub height: f32,
    /// Metres of tube, along its floor.
    pub length: f32,
    /// Where it meets open air: two for a hill passed through.
    pub openings: u32,
}

/// A point a road goes through ([`AckeeApi::road_build`], ABI 1.62).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoadPoint {
    /// The middle of the road, at the height its section measures from.
    pub position: AckeeVec3,
    /// How far its right side is turned up, in radians.
    pub bank: f32,
}

/// A point of a road cut across ([`AckeeApi::road_build`], ABI 1.62).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoadSectionPoint {
    /// Metres to the right of the middle; each point's is no less than the one's before it.
    pub offset: f32,
    /// Metres over the path.
    pub height: f32,
    /// Which of the road's materials the strip from here to the next point wears, 0 to 31.
    pub slot: u32,
}

/// What holds a road up and back ([`AckeeApi::road_build`], ABI 1.62). A versioned struct, so set
/// `struct_size` to `sizeof(AckeeRoadDesc)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoadDesc {
    pub struct_size: u32,
    /// `ACKEE_ROAD_*`.
    pub flags: u32,
    /// The slot of its sides, walls, underside and supports.
    pub structure_slot: u32,
    /// How thick a deck is, in metres.
    pub deck: f32,
    /// Metres over the ground past which it is a deck.
    pub bridge_above: f32,
    /// Metres under the ground past which the hill is left as it is, for a tunnel.
    pub buried_below: f32,
    /// Metres between supports; none at 0.
    pub support_spacing: f32,
    pub support_width: f32,
    /// Metres of ground beside it that are levelled with it, and over which that eases out.
    pub shoulder: f32,
    pub falloff: f32,
}

/// A road as a query column holds it (ABI 1.62): the query term `"Road"`, on the entity
/// `road_build` answers. The engine's to write.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoadData {
    pub length: f32,
    pub width: f32,
    /// Metres of it that are decks.
    pub raised: f32,
    /// The steepest it climbs, as a rise over a run.
    pub grade: f32,
}

/// A junction as a query column holds it (ABI 1.62): the query term `"RoadJunction"`, on the
/// entity `road_junction_build` answers. The engine's to write.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoadJunctionData {
    /// Metres from its middle to the furthest of it.
    pub reach: f32,
    /// How many roads meet in it.
    pub roads: u32,
}

/// Where a heightmap goes ([`AckeeApi::terrain_import_heightmap`], ABI 1.62). A versioned struct,
/// so set `struct_size` to `sizeof(AckeeHeightmapDesc)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeHeightmapDesc {
    pub struct_size: u32,
    /// `ACKEE_TERRAIN_CLEAR_*`: what is cleared under it.
    pub flags: u32,
    /// Its middle in the world. `y` is the height ground at the image's sea level gets.
    pub center: AckeeVec3,
    /// Metres it covers along X and Z.
    pub size: AckeeVec2,
    /// Metres from the image's darkest to its brightest.
    pub scale: f32,
    /// The value, 0 (darkest) to 1 (brightest), that is sea level.
    pub sea_level: f32,
    /// Metres at its edge over which it eases into the ground that is there.
    pub falloff: f32,
    /// A RAW file's width and height; square when 0.
    pub raw_width: u32,
    pub raw_height: u32,
    /// The values of a float image that are darkest and brightest; 0 to 1 when they are equal.
    pub range_low: f32,
    pub range_high: f32,
}

/// A rectangle of ground ([`AckeeApi::terrain_buildable`], [`AckeeApi::terrain_level_area`], ABI
/// 1.62). A versioned struct, so set `struct_size` to `sizeof(AckeeGroundArea)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeGroundArea {
    pub struct_size: u32,
    /// The layers whose colliders block it.
    pub layer_mask: u32,
    /// Its middle in the world; `y` is not read.
    pub center: AckeeVec3,
    /// Its turn about Y, in radians.
    pub yaw: f32,
    /// Metres along its own X and Z.
    pub size: AckeeVec2,
    /// The steepest that is not too steep, in radians.
    pub max_slope: f32,
    /// How high over its highest ground it must be clear; not looked at when 0.
    pub clearance: f32,
    /// A thing that does not block it, such as the one being placed; zeroed for none.
    pub ignore: AckeeEntity,
}

/// What [`AckeeApi::terrain_buildable`] found (ABI 1.62).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeGroundReport {
    /// What stands against it, `ACKEE_GROUND_*`; 0 for nothing.
    pub flags: u32,
    /// World heights of its ground.
    pub lowest: f32,
    pub highest: f32,
    pub mean: f32,
    /// Its steepest, in radians.
    pub slope: f32,
    /// Something that blocks it; zeroed for nothing.
    pub blocked_by: AckeeEntity,
}

/// A one-way lane ([`AckeeApi::lane_add`], ABI 1.63). A versioned struct, so set `struct_size` to
/// `sizeof(AckeeLaneDesc)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLaneDesc {
    pub struct_size: u32,
    /// Who may use it, as bits a game gives its own meaning: cars, buses, boats.
    pub kinds: u32,
    pub width: f32,
    /// Metres a second drivers keep to.
    pub speed: f32,
    /// Who goes first where lanes cross: the greater.
    pub priority: i32,
}

/// The lanes of a road ([`AckeeApi::lanes_from_road`], ABI 1.63). A versioned struct, so set
/// `struct_size` to `sizeof(AckeeRoadLanes)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRoadLanes {
    pub struct_size: u32,
    /// `ACKEE_LANES_*`.
    pub flags: u32,
    pub kinds: u32,
    /// Lanes the way the road was built, and the other way; 8 of each at most.
    pub forward: u32,
    pub backward: u32,
    pub width: f32,
    /// Metres between the two directions.
    pub median: f32,
    pub speed: f32,
    pub priority: i32,
}

/// A place on a lane (ABI 1.63).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLanePlace {
    /// 0 for none.
    pub lane: u32,
    /// Metres from the lane's start.
    pub distance: f32,
}

/// A lane at a place along it ([`AckeeApi::lane_state`], ABI 1.63).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLaneState {
    pub position: AckeeVec3,
    /// The way it goes there.
    pub heading: AckeeVec3,
    pub length: f32,
    pub width: f32,
    pub speed: f32,
    /// How full it is, 0 to 1.
    pub busy: f32,
    pub kinds: u32,
    /// `ACKEE_LANE_*`.
    pub flags: u32,
}

/// How a driver drives ([`AckeeApi::traffic_driver_add`], ABI 1.63). A versioned struct, so set
/// `struct_size` to `sizeof(AckeeTrafficDriverDesc)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTrafficDriverDesc {
    pub struct_size: u32,
    /// `ACKEE_TRAFFIC_PULL_OVER`.
    pub flags: u32,
    /// Which lanes it may use.
    pub kinds: u32,
    /// What the ways it wanders are picked by; the same for the same seed.
    pub seed: u32,
    pub length: f32,
    /// How high the entity stands over the lane, in metres.
    pub height: f32,
    /// A share of each lane's speed it drives at.
    pub pace: f32,
    /// Metres a second squared it speeds up by, and slows comfortably by.
    pub acceleration: f32,
    pub braking: f32,
    /// Seconds it keeps behind the one in front, and metres between them when they stand.
    pub headway: f32,
    pub gap: f32,
}

/// A driver as a query column holds it (ABI 1.63): the query term `"TrafficDriver"`, on entities of
/// `traffic_driver_add`. A system may write where it goes, how it drives, and where it is.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTrafficDriverData {
    /// Where it is.
    pub lane: u32,
    pub distance: f32,
    pub speed: f32,
    /// Metres to the right of the lane's middle, while it changes lanes.
    pub side: f32,
    /// Where it goes; lane 0 for nowhere in particular.
    pub goal_lane: u32,
    pub goal_distance: f32,
    /// `ACKEE_TRAFFIC_*`. The engine's to write.
    pub state: u32,
    pub kinds: u32,
    pub length: f32,
    pub pace: f32,
    pub acceleration: f32,
    pub braking: f32,
    pub headway: f32,
    pub gap: f32,
}

/// A stop of a timetable ([`AckeeApi::timetable_add`], ABI 1.63).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTrafficStop {
    pub place: AckeeLanePlace,
    /// The least seconds a driver stands there.
    pub dwell: f32,
}

/// A driver's timetable as a query column holds it (ABI 1.63): the query term `"ScheduledRoute"`. A
/// system may write both to send it elsewhere.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeScheduledRouteData {
    /// The number `timetable_add` answered.
    pub timetable: u32,
    /// The stop it goes to or stands at, from 0.
    pub stop: u32,
}

/// Where a data overlay lies and how its values are coloured ([`AckeeApi::overlay_set`], ABI
/// 1.62). A versioned struct, so set `struct_size` to `sizeof(AckeeOverlayDesc)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeOverlayDesc {
    pub struct_size: u32,
    /// `ACKEE_OVERLAY_*`.
    pub flags: u32,
    /// Cells along X and Z.
    pub columns: u32,
    pub rows: u32,
    /// The grid's corner with the least X and Z, in the world; `y` is not read.
    pub origin: AckeeVec3,
    /// Metres along a cell's side.
    pub cell: f32,
    /// The values of the first colour and the last.
    pub low: f32,
    pub high: f32,
    /// World heights it tints between, such as a layer of pipes seen with `terrain_set_xray`; all
    /// heights when they are equal.
    pub bottom: f32,
    pub top: f32,
}

/// A body of water as a query column holds it (ABI 1.61): the query term `"WaterBody"`. Writing
/// `level` puts it there, and `target` and `rate` send it on its way; `color` and `clarity` are
/// what `water_set_look` takes. A river's level is not its to change.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeWaterBodyData {
    /// Where its surface is now, without waves, as a world height.
    pub level: f32,
    /// The level it is on its way to.
    pub target: f32,
    /// How fast, in metres a second; at once when 0.
    pub rate: f32,
    /// Square metres under it, of a body `water_fill` made; the engine's to write.
    pub area: f32,
    /// Its colour, each channel 0 to 1.
    pub color: AckeeVec3,
    /// The metres of it through which almost nothing is seen.
    pub clarity: f32,
}

/// What an entity with a collider wears while it is in water (ABI 1.61): the query term
/// `"InWater"`, which the engine adds, keeps and removes, so a system can trigger on either.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeInWaterData {
    /// The body of water.
    pub body: AckeeEntity,
    /// Metres from the surface down to the lowest of its collider.
    pub depth: f32,
    /// How much of its collider's height is under, 0 to 1.
    pub submerged: f32,
}

/// The data of `water.Enter` and `water.Exit` (ABI 1.61), raised on the entity.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeWaterEventData {
    /// The body of water.
    pub body: AckeeEntity,
}

/// A point light as a query column holds it (ABI 1.57): the query term `"PointLight"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeePointLightData {
    /// Linear RGB.
    pub color: AckeeVec3,
    /// Lumens.
    pub intensity: f32,
    pub range: f32,
    /// Kelvin; 6500 is white.
    pub temperature: f32,
    pub radius: f32,
    /// 0 or 1.
    pub shadows: u32,
}

/// A spot light as a query column holds it (ABI 1.57): the query term `"SpotLight"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeSpotLightData {
    pub color: AckeeVec3,
    /// Candela along the axis.
    pub intensity: f32,
    pub range: f32,
    /// Half-angles in radians.
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub temperature: f32,
    pub radius: f32,
    pub volumetric: f32,
    pub shadows: u32,
}

/// A directional light as a query column holds it (ABI 1.57): the query term
/// `"DirectionalLight"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeDirectionalLightData {
    pub color: AckeeVec3,
    /// Kilolux.
    pub intensity: f32,
    pub ambient: AckeeVec3,
    pub temperature: f32,
    pub angular_diameter: f32,
    pub shadows: u32,
}

/// A camera as a query column holds it (ABI 1.57): the query term `"Camera"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeCameraData {
    pub fov_y_radians: f32,
    pub near: f32,
    pub far: f32,
    /// 0 or 1: the first active camera draws the frame.
    pub active: u32,
}

/// A circular sculpt of the ground ([`AckeeApi::terrain_sculpt`], ABI 1.55). A versioned
/// struct, so set `struct_size` to `sizeof(AckeeTerrainSculpt)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeTerrainSculpt {
    pub struct_size: u32,
    /// `ACKEE_SCULPT_RAISE`, `_LOWER`, `_SMOOTH`, `_FLATTEN` or `_NOISE`.
    pub tool: u32,
    /// `ACKEE_TERRAIN_CLEAR_TREES`, `ACKEE_TERRAIN_CLEAR_GRASS`: cleared within the radius.
    pub flags: u32,
    /// The circle's centre in the world; its `y` is not read.
    pub center: AckeeVec3,
    /// Metres to the circle's edge.
    pub radius: f32,
    /// The part of the radius (0 to 1) at full strength; beyond it the effect eases out.
    pub hardness: f32,
    /// Metres for raise, lower and noise; 0 to 1 for smooth and flatten.
    pub amount: f32,
    /// Flatten's height, in the world.
    pub target_height: f32,
    /// Noise's feature size in metres.
    pub noise_size: f32,
    /// Noise's seed.
    pub seed: u32,
}

/// A run of a runtime mesh's indices and the material slot it wears ([`AckeeApi::mesh_create`],
/// ABI 1.54).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AckeeSubmesh {
    /// The first index of the run, into the mesh's `indices`.
    pub first_index: u32,
    /// How many indices: a multiple of three.
    pub index_count: u32,
    /// Which of an entity's materials this run wears.
    pub material_slot: u32,
}

/// A runtime material's parameters ([`AckeeApi::material_create`], ABI 1.54). A versioned
/// struct, so set `struct_size` to `sizeof(AckeeMaterialDesc)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeMaterialDesc {
    pub struct_size: u32,
    /// `ACKEE_MATERIAL_DOUBLE_SIDED`, `ACKEE_MATERIAL_NO_SHADOWS`.
    pub flags: u32,
    /// Linear RGBA. An alpha below 1 blends.
    pub base_color: AckeeColor,
    /// Linear RGB, added on top of the lighting.
    pub emissive: AckeeVec3,
    /// 0 (mirror) to 1 (chalk).
    pub roughness: f32,
    /// 0 (paint, stone) to 1 (bare metal).
    pub metallic: f32,
    /// How many times the texture repeats per UV unit, in U and V; 0 is 1.
    pub uv_scale: AckeeVec2,
}

/// A navigation link, for [`AckeeApi::nav_link`] (ABI 1.53).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeNavLink {
    /// Where the link starts, in the world: its entity's position when the navigation was
    /// built.
    pub start: AckeeVec3,
    /// Where it ends, in the world: the far end.
    pub end: AckeeVec3,
    /// `ACKEE_NAV_LINK_JUMP` to `ACKEE_NAV_LINK_CUSTOM`.
    pub kind: u32,
    /// `ACKEE_NAV_LINK_BIDIRECTIONAL`, `ACKEE_NAV_LINK_ENABLED`, `ACKEE_NAV_LINK_JOINED`.
    pub flags: u32,
    /// How far from each end the navigation looked for a floor to join it to, in metres.
    pub radius: f32,
    /// What a path pays to take the link, as a multiple of its length.
    pub cost: f32,
}

/// The date and time, for [`AckeeApi::clock_now`] (ABI 1.53).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AckeeClock {
    /// Seconds since 1970-01-01 00:00:00 UTC, leap seconds not counted.
    pub unix_seconds: i64,
    /// Local time less UTC, in seconds: 3600 an hour east of Greenwich. 0 where the machine
    /// would not say.
    pub utc_offset_seconds: i32,
    /// `ACKEE_CLOCK_SIMULATED`.
    pub flags: u32,
}

/// The window's latest latency figures ([`AckeeApi::latency_report`], ABI 1.51), every time in
/// milliseconds. A versioned struct, so set `struct_size` to `sizeof(AckeeLatencyReport)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeLatencyReport {
    pub struct_size: u32,
    /// How many frames the driver's figures are the mean of; 0 where the driver has reported
    /// nothing (no technology, the mode's report not filled yet), and every figure after
    /// `input_to_present_ms` is then 0.
    pub driver_frames: u32,
    /// The newest frame whose real present returned, as the engine numbers frames.
    pub frame: u64,
    /// The engine's own measure: from a frame's input being read to the present of its real
    /// frame returning, smoothed.
    pub input_to_present_ms: f32,
    /// The driver's: from the simulation's start to the GPU finishing the frame.
    pub driver_total_ms: f32,
    /// From the simulation's start to the driver handing the frame on.
    pub driver_game_ms: f32,
    /// From the frame entering the OS render queue to the GPU finishing it.
    pub driver_render_ms: f32,
    pub simulation_ms: f32,
    pub render_submit_ms: f32,
    pub present_ms: f32,
    pub driver_ms: f32,
    pub os_render_queue_ms: f32,
    pub gpu_render_ms: f32,
}

/// What a graph's first motion-matching node chose on its last tick
/// ([`AckeeApi::animation_match_state`], ABI 1.51). The clip's name goes beside it, in the call's
/// text buffer.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeMatchState {
    /// Seconds into the clip it plays after the tick.
    pub time: f32,
    /// The cheapest candidate's cost (the whole squared distance from the query) on a tick it
    /// searched; 0 on one it did not.
    pub cost: f32,
    /// The clip's name's whole length in bytes.
    pub clip_length: u32,
    /// Whether it searched this tick, and whether it switched to what it found.
    pub searched: bool,
    pub switched: bool,
}

/// A cell of a point graph's grid ([`AckeeApi::procedural_request_cells`], ABI 1.51): its x and
/// z, in cells of the graph's size from the world's origin.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeCellXZ {
    pub x: i32,
    pub z: i32,
}

/// A cell a runtime procedural volume holds ([`AckeeApi::procedural_cells`], ABI 1.51), and the
/// hash of what it made.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeProceduralCell {
    pub cell: AckeeCellXZ,
    pub hash: u64,
}

/// A frame on a spline ([`AckeeApi::spline_sample`], ABI 1.51): a world position and three unit
/// directions.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeSplineFrame {
    pub position: AckeeVec3,
    pub forward: AckeeVec3,
    pub right: AckeeVec3,
    pub up: AckeeVec3,
}

/// What a positional sound comes from ([`AckeeApi::sound_shape_set`], ABI 1.51): `kind`
/// (`ACKEE_SOUND_SHAPE_*`) names the fields that count. A versioned struct, so set
/// `struct_size` to `sizeof(AckeeSoundShape)`. Metres and degrees; `outer_gain` is linear.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeSoundShape {
    pub struct_size: u32,
    pub kind: u32,
    /// A sphere's or a capsule's radius.
    pub radius: f32,
    /// Half a capsule's segment, along its rotation's Y.
    pub half_height: f32,
    /// A box's half extents.
    pub half_extents: AckeeVec3,
    /// A box's or a capsule's rotation (a quaternion; all zeros is none).
    pub rotation: AckeeQuat,
    /// Which way a cone faces, in the world.
    pub forward: AckeeVec3,
    /// A cone's inner angle (the whole cone's), within which it is at full volume.
    pub inner_degrees: f32,
    /// A cone's outer angle, beyond which it is at `outer_gain`.
    pub outer_degrees: f32,
    pub outer_gain: f32,
}

/// A cue an entity's ability played ([`AckeeApi::ability_cue_next`], ABI 1.51): the
/// activation's serial (the ability's activation count when it started) and the lengths of the
/// ability's path and the cue's name, written back to back beside it. `predicted` marks a cue a
/// client's prediction played that the server has not answered yet.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeCue {
    pub serial: u32,
    pub ability_length: u32,
    pub cue_length: u32,
    pub predicted: bool,
}

/// A camera shake ([`AckeeApi::camera_shake`], ABI 1.51): seeded value noise (no random
/// state), faded out over its last `blend_out` seconds. A versioned struct, so set
/// `struct_size` to `sizeof(AckeeShake)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeShake {
    pub struct_size: u32,
    /// Seconds.
    pub duration: f32,
    /// Noise cycles a second (0 for the default, 12).
    pub frequency: f32,
    /// Metres along the camera's right, up and back.
    pub position: AckeeVec3,
    /// Degrees of pitch, yaw and roll.
    pub rotation: AckeeVec3,
    /// Seconds at the end it fades out over.
    pub blend_out: f32,
    pub seed: u32,
}

/// A modifier laid over the directed camera's view ([`AckeeApi::camera_modifier_add`],
/// ABI 1.51): a field-of-view kick and an offset in the camera's frame, blended in and out. A
/// versioned struct, so set `struct_size` to `sizeof(AckeeCameraModifier)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeCameraModifier {
    pub struct_size: u32,
    /// Degrees added to the field of view.
    pub fov: f32,
    /// Metres along the camera's right, up and back.
    pub offset: AckeeVec3,
    /// Seconds in all; 0 lasts until it is removed.
    pub duration: f32,
    pub blend_in: f32,
    pub blend_out: f32,
}

/// A player of the match ([`AckeeApi::rules_player`], ABI 1.51). A versioned struct, so set
/// `struct_size` to `sizeof(AckeePlayerState)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeePlayerState {
    pub struct_size: u32,
    pub id: u32,
    pub score: i32,
    pub kills: u32,
    pub deaths: u32,
    /// Seconds until they respawn, while dead.
    pub respawn_in: f32,
    /// The whole lengths of the name and the team written beside it.
    pub name_length: u32,
    pub team_length: u32,
    pub alive: bool,
    /// Whether they are on a team (the rules have teams).
    pub has_team: bool,
}

/// A value kept across scene changes ([`AckeeApi::persist_set`], [`AckeeApi::persist_get`],
/// ABI 1.51): `kind` (`ACKEE_PERSIST_*`) names the member that holds it; text goes beside it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeePersistValue {
    pub kind: u32,
    pub boolean: bool,
    pub integer: i64,
    pub number: f64,
}

/// One field of a typed record ([`AckeeApi::record_save`], [`AckeeApi::record_load`],
/// ABI 1.51): its type (`ACKEE_RECORD_*`) names the member that holds it; its name, and a text's
/// or a text list's text (one item a line), are byte ranges of the call's text.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeRecordField {
    pub type_: u32,
    pub name_start: u32,
    pub name_length: u32,
    pub text_start: u32,
    pub text_length: u32,
    pub boolean: bool,
    pub integer: i64,
    pub number: f64,
}

/// Where a network replay is ([`AckeeApi::net_replay_state`], ABI 1.51): the tick shown, the
/// recording's first and last ticks, how many keyframes it has (where seeking lands) and
/// whether it has played to its end.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeReplayState {
    pub tick: u64,
    pub first: u64,
    pub last: u64,
    pub keyframes: u32,
    pub finished: bool,
}

/// What kind of console variable [`AckeeApi::cvar_register`] registers (ABI 1.51): a
/// versioned struct, so set `struct_size` to `sizeof(AckeeCvarDesc)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeCvarDesc {
    pub struct_size: u32,
    /// `ACKEE_CVAR_BOOL` .. `ACKEE_CVAR_CHOICE`.
    pub kind: u32,
    /// An int's or float's range, inclusive; `min == max` for none.
    pub min: f64,
    pub max: f64,
    /// `ACKEE_CVAR_SHIPPING`, `ACKEE_CVAR_CHEAT`.
    pub flags: u32,
}

/// One condition of an [`AckeeLobbyQuery`] (ABI 1.51): the lobby's data under `key` compared
/// (`ACKEE_LOBBY_*`) with `text`, or with `number` when `is_number` (data that is not a number
/// fails a number filter).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeLobbyFilter {
    pub key: AckeeStr,
    pub comparison: i32,
    pub is_number: bool,
    pub text: AckeeStr,
    pub number: i64,
}

/// What [`AckeeApi::lobby_search`] looks for (ABI 1.51): `filter_count` filters (at most
/// [`ACKEE_LOBBY_FILTERS_MAX`]; the rest are not read), lobbies with at least `open_slots`
/// places free (0 for any), `distance` (`ACKEE_LOBBY_DISTANCE_*`) and at most `max_results`
/// lobbies (0 for the store's limit).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeLobbyQuery {
    pub filters: [AckeeLobbyFilter; ACKEE_LOBBY_FILTERS_MAX],
    pub filter_count: u32,
    pub open_slots: u32,
    pub distance: i32,
    pub max_results: u32,
}

/// How [`AckeeApi::ui_text_styled`] draws text (ABI 1.51, Phase 70c): a versioned struct, so
/// set `struct_size` to `sizeof(AckeeTextStyle)`. Zero elsewhere is the plain text box.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTextStyle {
    pub struct_size: u32,
    /// `ACKEE_TEXT_DISTANCE_FIELD`, `ACKEE_TEXT_JUSTIFY`, `ACKEE_TEXT_ELLIPSIS`.
    pub flags: u32,
    /// At most this many lines; zero is any number.
    pub max_lines: u32,
    /// UI units added between characters.
    pub letter_spacing: f32,
    /// Lines this many times the size apart; zero is one.
    pub line_height: f32,
    /// An outline round each glyph this many UI units wide; zero is none.
    pub outline_width: f32,
    pub outline_color: AckeeColor,
    /// A shadow this far right and down in UI units, behind the outline; a transparent
    /// `shadow_color` is none.
    pub shadow_offset: AckeeVec2,
    /// How far the shadow's edge spreads in UI units (soft with the distance field, hard with
    /// the coverage atlas).
    pub shadow_softness: f32,
    pub shadow_color: AckeeColor,
}

/// An event for an effect's data channel (ABI 1.51, [`AckeeApi::fx_channel_write`]): a
/// versioned struct, so set `struct_size` to `sizeof(AckeeChannelEvent)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeChannelEvent {
    pub struct_size: u32,
    /// World metres.
    pub position: AckeeVec3,
    /// The surface's normal, or the way the event faces: the burst points along it.
    pub normal: AckeeVec3,
    /// Scales the burst's particle count, 0 to 1.
    pub strength: f32,
}

/// One binding of an input action (ABI 1.49).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeBinding {
    /// `ACKEE_BINDING_*`.
    pub kind: u32,
    /// A key's `ACKEE_KEY_*` (`ACKEE_KEY_UNKNOWN` for a key the ABI has no code for), a mouse
    /// button's `ACKEE_MOUSE_*`, the wheel's `ACKEE_WHEEL_*`, a pad button's
    /// `ACKEE_PAD_BUTTON_*` or a pad axis's `ACKEE_PAD_AXIS_*`.
    pub code: u32,
    /// A pad axis's way, `ACKEE_AXIS_POSITIVE` or `ACKEE_AXIS_NEGATIVE`; otherwise 0.
    pub direction: u32,
    /// How far a pad axis is pushed before the binding is down, 0 to 1; otherwise 0.
    pub threshold: f32,
}

/// A crowd's distance bands (ABI 1.49), in metres from the camera.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeCrowdBands {
    /// Within it members play every baked frame. (Not `near`, which Windows' headers take.)
    pub near_distance: f32,
    /// Within it every second frame, past it every fourth; at least `near_distance`.
    pub mid_distance: f32,
    /// Past it nobody is drawn; 0 for never.
    pub cull_distance: f32,
}

/// An entity's impostor (ABI 1.49): what a scene's `impostor` section says.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeImpostor {
    /// Metres from the camera past which the impostor is drawn.
    pub distance: f32,
    /// Metres over which the model dithers out as the impostor dithers in.
    pub fade: f32,
    /// Views across the octahedron's side.
    pub frames: u32,
    /// Texels across each view.
    pub resolution: u32,
    /// 1 for views from above only (things standing on the ground), 0 for all round.
    pub hemisphere: u32,
    /// 1 when the impostor casts shadows past its distance.
    pub shadows: u32,
}

/// A component a component requires (ABI 1.49), in [`AckeeComponentExt::requirements`]: added
/// with its defaults whenever the component is added to an entity without it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeRequirementInfo {
    /// Named as [`AckeeApi::component_require`] names it: `module.Type`, a short name only
    /// one module uses (the declaring module's own first), or an engine component's name.
    pub required: AckeeStr,
}

/// An agent of a walking crowd (ABI 1.48). Positions are relative to the crowd's entity, on
/// its ground plane (y is 0).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeCrowdAgent {
    pub position: AckeeVec3,
    /// Metres per second.
    pub velocity: AckeeVec3,
    pub goal: AckeeVec3,
    /// 1 once the agent has arrived at its goal, else 0.
    pub arrived: u32,
    /// How far it is from the camera, which sets how often it steers: 0 near, 1 mid, 2 far.
    pub band: u32,
}

/// A member of a crowd (ABI 1.44).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVatMember {
    /// Relative to the crowd's entity.
    pub position: AckeeVec3,
    /// About +Y, radians.
    pub yaw: f32,
    pub scale: f32,
    /// Index into the crowd's clips, in the order its `*.vat.ron` lists them.
    pub clip: u32,
    /// Seconds into the clip.
    pub time: f32,
    /// 1 at the clip's own rate.
    pub speed: f32,
}

/// How broken a destructible is (ABI 1.43).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeDestructibleState {
    pub pieces: u32,
    /// Pieces no longer on the original body.
    pub pieces_off: u32,
    pub connections: u32,
    pub broken: u32,
}

/// Something that happened to a connection this frame (ABI 1.42).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeeConnectionEvent {
    /// `ACKEE_CONNECTION_*`.
    pub kind: u32,
    /// The client it happened to: for a rejoin its old id, for a host that left the client
    /// taking over.
    pub client: u32,
    /// For a rejoin, the client's new id; otherwise 0.
    pub new_client: u32,
}

/// A local player (ABI 1.41).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeePlayerInfo {
    /// The player's pad as the pad calls number it (1 to 8), or 0 for the keyboard and mouse.
    pub pad: u32,
    /// The pad's family (`ACKEE_PAD_FAMILY_*`); `ACKEE_PAD_FAMILY_NONE` for the keyboard.
    pub family: u32,
    /// The player's pad went and has not come back.
    pub lost: bool,
}

/// Something that happened to the local players this frame (ABI 1.41).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AckeePlayerEvent {
    /// `ACKEE_PLAYER_JOINED`, `_LOST`, `_RETURNED` or `_LEFT`.
    pub kind: u32,
    pub player: u32,
}

/// A pad's motion sensors (ABI 1.41), in the pad's frame: x right, y up, z towards the player.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeePadMotion {
    /// Turn rates, radians a second.
    pub gyro: AckeeVec3,
    /// Acceleration, metres a second squared, gravity included.
    pub accel: AckeeVec3,
}

/// How an adaptive trigger pushes back (ABI 1.41). Positions and strengths run 0 to 1.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTriggerEffect {
    /// `ACKEE_TRIGGER_*`.
    pub kind: u32,
    pub start: f32,
    pub end: f32,
    pub strength: f32,
    /// Buzzes a second, for `ACKEE_TRIGGER_VIBRATION`.
    pub frequency: f32,
}

/// Where the world's origin is (ABI 1.38).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeWorldOrigin {
    /// Absolute metres.
    pub x: f64,
    pub y: f64,
    pub z: f64,
    /// Rebases so far: a module that cached an absolute position looks again when it changes.
    pub epoch: u64,
}

/// Which cell of which table (ABI 1.37): each a UTF-8 string and its length in bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeTableRef {
    pub path: *const c_char,
    pub path_length: usize,
    pub key: *const c_char,
    pub key_length: usize,
    pub column: *const c_char,
    pub column_length: usize,
}

/// A table cell (ABI 1.37).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeTableCell {
    /// `ACKEE_CELL_*`.
    pub kind: u32,
    pub reserved: u32,
    pub int_value: i64,
    pub float_value: f64,
}

/// A free smart-object slot (ABI 1.37).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeSmartSlot {
    pub object: AckeeEntity,
    pub slot: u32,
    /// Where its user stands, in the world.
    pub position: AckeeVec3,
    /// Which way they face: degrees about +Y in the world.
    pub yaw: f32,
    /// From the point asked about.
    pub distance: f32,
}

/// The weather at one place (ABI 1.36).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeWeatherSample {
    pub cloud_cover: f32,
    /// 0 stratus, 1 cumulus, 2 cumulonimbus, blended between.
    pub cloud_type: f32,
    /// 0 to 1.
    pub precipitation: f32,
    /// Degrees Celsius.
    pub temperature: f32,
    /// 0 to 1.
    pub humidity: f32,
    /// Degrees clockwise from north the wind blows towards.
    pub wind_direction: f32,
    /// Metres a second, before the gust.
    pub wind_speed: f32,
    pub fog_density: f32,
    /// Strikes a minute.
    pub lightning_rate: f32,
    /// How far one can see, metres (infinite in clear air).
    pub visibility: f32,
    /// What is falling, as `ACKEE_PRECIPITATION_*`.
    pub kind: u32,
}

/// A storm cell's make (ABI 1.36): see `ackee_scene::weather_map::StormCellDesc`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeStormCell {
    pub radius: f32,
    pub precipitation: f32,
    pub lightning_rate: f32,
    pub wind: f32,
    pub grow: f32,
    pub hold: f32,
    pub decay: f32,
    pub drift: f32,
    pub chill: f32,
}

/// A storm in the sky (ABI 1.36).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeStorm {
    pub id: u64,
    /// World X, Z of its centre.
    pub x: f32,
    pub z: f32,
    /// Seconds since it was born.
    pub age: f32,
    /// How built it is, 0 to 1.
    pub strength: f32,
}

/// The season (ABI 1.36).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeSeason {
    /// `ACKEE_SEASON_*`.
    pub season: u32,
    /// How far through it, 0 to 1.
    pub progress: f32,
    /// −1 midwinter to 1 midsummer.
    pub warmth: f32,
}

/// A point a scatter layer places (ABI 1.34): on the ground, turned and scaled.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeScatterPoint {
    pub position: AckeeVec3,
    /// Radians around +Y.
    pub yaw: f32,
    pub scale: f32,
}

/// What gameplay asks of a vehicle this step (ABI 1.32).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleInput {
    /// -1 to 1: forward drives; backward brakes while rolling forward, then reverses.
    pub throttle: f32,
    /// 0 to 1.
    pub brake: f32,
    /// -1 (left) to 1 (right).
    pub steer: f32,
    pub handbrake: bool,
}

/// A vehicle as its last physics step left it (ABI 1.32).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeVehicleState {
    /// 1 and up forward, -1 reverse, 0 neutral.
    pub gear: i32,
    pub rpm: f32,
    /// Metres a second along the chassis's forward (-Z).
    pub speed: f32,
    /// The steering angle, radians, right positive.
    pub steer: f32,
    pub wheel_count: u32,
    pub wheels_on_ground: u32,
}

/// One wheel of a vehicle, for drawing it and for its sounds (ABI 1.32).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeVehicleWheel {
    /// The wheel's centre and rotation in the world: down its suspension, steered and rolled.
    pub position: AckeeVec3,
    pub rotation: AckeeQuat,
    /// Metres, mount to centre.
    pub suspension_length: f32,
    /// The slip angle, radians.
    pub slip: f32,
    /// What the suspension pushes with, newtons.
    pub load: f32,
    pub contact: bool,
    /// Past its grip, skidding.
    pub sliding: bool,
}

impl Default for AckeeVehicleWheel {
    fn default() -> Self {
        Self {
            position: AckeeVec3::default(),
            rotation: AckeeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            suspension_length: 0.0,
            slip: 0.0,
            load: 0.0,
            contact: false,
            sliding: false,
        }
    }
}

/// One point an environment query found (ABI 1.31).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AckeeQueryItem {
    pub position: AckeeVec3,
    /// The sum of its tests' weighted scores.
    pub score: f32,
}

/// One test a module has (ABI 1.30, Phase 44d): a component that, spawned into a scene loaded
/// headless, plays it for at most `frames` frames and reports with `test_fail` and
/// `test_pass`. A test that runs out of frames without failing passes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeTestInfo {
    /// NUL-terminated test name, unique in the module.
    pub name: *const c_char,
    /// NUL-terminated name of the component that runs it (unqualified, of this module).
    pub component: *const c_char,
    /// NUL-terminated scene to load, relative to the project's asset directory.
    pub scene: *const c_char,
    /// NUL-terminated input recording to replay, relative to the asset directory, or null.
    pub replay: *const c_char,
    /// Frames to run at most.
    pub frames: u32,
}

/// [`AckeeApi::nav_find_path`]: no path.
pub const ACKEE_NAV_PATH_NONE: u32 = 0;
/// [`AckeeApi::nav_find_path`]: the path reaches the goal.
pub const ACKEE_NAV_PATH_COMPLETE: u32 = 1;
/// [`AckeeApi::nav_find_path`]: the goal cannot be reached; the path ends as near as it gets.
pub const ACKEE_NAV_PATH_PARTIAL: u32 = 2;

/// [`AckeeNavPoint::flags`]: the path's first point.
pub const ACKEE_NAV_POINT_START: u32 = 1;
/// [`AckeeNavPoint::flags`]: the path's last point.
pub const ACKEE_NAV_POINT_END: u32 = 2;
/// [`AckeeNavPoint::flags`]: an off-mesh link starts here; the next point is where it lands.
/// Its kind is in the bits from [`ACKEE_NAV_LINK_KIND_SHIFT`] and its entity in `link`.
pub const ACKEE_NAV_POINT_LINK: u32 = 4;
/// Where a link point's kind sits in its flags: `(flags >> ACKEE_NAV_LINK_KIND_SHIFT) & 0xff`.
pub const ACKEE_NAV_LINK_KIND_SHIFT: u32 = 8;
/// A link kind: a jump.
pub const ACKEE_NAV_LINK_JUMP: u32 = 0;
/// A link kind: a drop off a ledge.
pub const ACKEE_NAV_LINK_DROP: u32 = 1;
/// A link kind: a ladder.
pub const ACKEE_NAV_LINK_LADDER: u32 = 2;
/// A link kind: a lift or an elevator.
pub const ACKEE_NAV_LINK_LIFT: u32 = 3;
/// A link kind: climbing a wall or crossing a ceiling.
pub const ACKEE_NAV_LINK_CLIMB: u32 = 4;
/// A link kind: anything else.
pub const ACKEE_NAV_LINK_CUSTOM: u32 = 5;

/// One corner of a path, for [`AckeeApi::nav_find_path`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeNavPoint {
    pub position: AckeeVec3,
    /// `ACKEE_NAV_POINT_*`, and a link's kind above [`ACKEE_NAV_LINK_KIND_SHIFT`].
    pub flags: u32,
    /// The entity whose `nav_link` starts here, for a link point; the null entity otherwise
    /// (and for links the bake generated from ledges, which have no entity).
    pub link: AckeeEntity,
}

/// Where [`AckeeApi::nav_raycast`] met a wall.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeNavHit {
    pub point: AckeeVec3,
    /// In the floor's plane, facing back along the walk.
    pub normal: AckeeVec3,
    /// How far along the walk, from 0 to 1.
    pub fraction: f32,
}

/// Result of [`AckeeApi::move_character`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeCharacterMove {
    pub translation: AckeeVec3,
    pub grounded: bool,
}

/// Result of [`AckeeApi::raycast`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeRayHit {
    pub entity: AckeeEntity,
    pub distance: f32,
    pub point: AckeeVec3,
    pub normal: AckeeVec3,
}

/// A shape for [`AckeeApi::shape_cast`]: `type_` is an `ACKEE_SHAPE_*` constant, and the
/// other fields apply to it (`radius` and `half_height` for balls, capsules, cylinders and
/// cones; `half_extents` for cuboids, with `radius` as the border of a round cuboid).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeShape {
    pub type_: u32,
    pub radius: f32,
    pub half_height: f32,
    pub half_extents: AckeeVec3,
}

/// Result of [`AckeeApi::shape_cast`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeShapeHit {
    pub entity: AckeeEntity,
    /// How far the shape travelled before touching.
    pub distance: f32,
    /// Where they touch, on the hit collider.
    pub point: AckeeVec3,
    /// The hit collider's surface normal there.
    pub normal: AckeeVec3,
    /// The shape already overlapped the collider where it started (`point` and `normal` are
    /// then approximate).
    pub started_inside: bool,
}

/// Rain, for [`AckeeWeather::precipitation_kind`].
pub const ACKEE_PRECIPITATION_RAIN: u32 = 0;
/// Snow, for [`AckeeWeather::precipitation_kind`].
pub const ACKEE_PRECIPITATION_SNOW: u32 = 1;

/// [`AckeeWeatherEvent::kind`]: what the weather is being asked for changed — a target set, a
/// preset applied, the clock moved. Raised on the edge, not every tick.
pub const ACKEE_WEATHER_EVENT_CHANGED: u32 = 0;
/// [`AckeeWeatherEvent::kind`]: a bolt came down.
pub const ACKEE_WEATHER_EVENT_LIGHTNING: u32 = 1;

/// The whole weather, for [`AckeeApi::weather_get`] and [`AckeeApi::weather_set`].
///
/// One struct rather than a getter and a setter per field, because the weather moves together:
/// a storm is cloud, rain, wind and lightning arriving over the same two minutes, and eleven
/// calls to say so would be eleven transitions of eleven different lengths. Read it, change
/// what the game cares about, pass it back.
///
/// Reading fills in the values **in force this tick**, not the targets, so a game that reads
/// and writes without changing anything asks for what it already has. `_reserved` is zero;
/// later minors may name some of it, and a module that writes anything else there may find a
/// later host disagreeing with it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeWeather {
    /// Local solar time in hours, 0 to 24. Snaps rather than easing.
    pub time_of_day: f32,
    /// Real seconds one game day takes; zero freezes the clock. Snaps.
    pub day_length: f32,
    /// Degrees north of the equator, negative south. Snaps.
    pub latitude: f32,
    /// Day of the year, 1 to 366. Snaps.
    pub date: u32,
    pub cloud_cover: f32,
    /// `ACKEE_PRECIPITATION_RAIN` or `ACKEE_PRECIPITATION_SNOW`. A switch, not a dial: there
    /// is nothing between rain and snow to walk through, so it too snaps.
    pub precipitation_kind: u32,
    pub precipitation_intensity: f32,
    pub wetness: f32,
    pub snow_cover: f32,
    pub fog_density: f32,
    /// Degrees clockwise from north of where the wind blows *towards*.
    pub wind_direction: f32,
    /// The steady wind in metres a second, before the gust.
    pub wind_speed: f32,
    pub wind_gustiness: f32,
    /// Strikes a minute a storm is aiming for.
    pub lightning_rate: f32,
    /// Degrees Celsius, which is what decides whether snow settles or melts.
    pub temperature: f32,
    pub _reserved: [u32; 5],
}

/// One thing the weather did this step, for [`AckeeApi::weather_event`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeWeatherEvent {
    /// An `ACKEE_WEATHER_EVENT_*` constant.
    pub kind: u32,
    /// Where a bolt came down, in world space; the origin for a change, which happens nowhere
    /// in particular.
    pub position: AckeeVec3,
    /// Metres from the active camera, which is where the thunder is heard from. A component
    /// that wants the distance from its own entity works it out from `position`, because this
    /// call takes no entity: the event did not happen to one.
    pub distance: f32,
    /// The fixed tick the weather decided on it — for a bolt a client is replaying late, the
    /// tick the server scheduled it on rather than the tick it flashed on.
    pub tick: u64,
}

/// What one of a character's feet is doing ([`AckeeApi::foot_state`], ABI 1.24).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeFootState {
    /// Where the foot is pinned, in world space; zero while it is not.
    pub pinned_at: AckeeVec3,
    /// How far the foot rolled onto its ball at the last fixed step, radians.
    pub toe_roll: f32,
    /// The ratio its stride is scaled by along the direction of travel: one unless stride
    /// warping is on and the character outpaces or lags its root motion.
    pub stride_ratio: f32,
    /// The `ACKEE_FOOT_*` features on for the foot.
    pub features: u32,
    /// Whether the foot is pinned where it planted.
    pub locked: bool,
}

/// Result of [`AckeeApi::ragdoll_get_state`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeRagdollState {
    /// An `ACKEE_RAGDOLL_*` constant.
    pub mode: u32,
    pub bone_count: u32,
    /// How much of the visible pose comes from the bodies: 0 animation, 1 ragdoll.
    pub blend: f32,
    pub getting_up: bool,
}

/// A data component or a module resource (ABI 1.52): plain data, stored by the engine and moved
/// by copying its bytes, so it has no constructor and no destructor.
///
/// Its fields may be numbers, booleans, vectors, quaternions, colours, matrices, enums,
/// entities, structs of those and fixed-size arrays of those. Strings, dynamic arrays and assets
/// are refused at load with the field named: text belongs in a behaviour or a resource the
/// engine owns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeDataInfo {
    /// NUL-terminated name, unique within the module; addressed as `module.Name`.
    pub name: *const c_char,
    pub size: u64,
    pub align: u64,
    pub fields: *const AckeeFieldInfo,
    pub field_count: u32,
    /// `sizeof(AckeeFieldExt)` as built by the module.
    pub field_ext_size: u32,
    /// One entry per field, or null.
    pub field_ext: *const AckeeFieldExt,
    /// `size` bytes of the value a new instance starts as, or null for all zeros.
    pub defaults: *const c_void,
    /// `ACKEE_DATA_*` flags.
    pub flags: u32,
    pub _reserved: u32,
}

/// One term of a system's query (ABI 1.52).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeTermInfo {
    /// A data component (`module.Name`, or a name only one module uses), or one of the engine
    /// components a query can name: `Transform` (read and write), `GlobalTransform` and `Parent`
    /// (read only).
    pub component: AckeeStr,
    /// An `ACKEE_TERM_*` constant.
    pub access: u32,
    pub _reserved: u32,
}

/// A system's query: its terms (ABI 1.52). The terms that hand out a column (`READ`, `WRITE`,
/// `WRITE_MARKED`) give a chunk's columns, in term order.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeQueryInfo {
    pub terms: *const AckeeTermInfo,
    pub term_count: u32,
    /// `sizeof(AckeeTermInfo)` as built by the module.
    pub term_size: u32,
}

/// A module resource a system reads or writes (ABI 1.52).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeResourceAccess {
    /// The resource, named as a data component is.
    pub resource: AckeeStr,
    /// 1 to write it, 0 to read it.
    pub write: u32,
    pub _reserved: u32,
}

/// A module system (ABI 1.52): a function the schedule runs beside the engine's own systems, with
/// declared queries, handed a chunk of rows at a time.
///
/// What it declares is all it can reach: its queries' columns, its resources, its commands.
/// The schedule runs it beside any system that provably touches none of the same things.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeSystemInfo {
    /// NUL-terminated name, unique within the module; addressed as `module.name`.
    pub name: *const c_char,
    /// An `ACKEE_STAGE_*` constant.
    pub stage: u32,
    /// `ACKEE_SYSTEM_*` flags.
    pub flags: u32,
    /// Systems this one runs before: other module systems (`module.name`, or a name of its own
    /// module) or the engine's labels (`scripts`, `physics`, ...). An unknown one is refused at
    /// load.
    pub before: *const AckeeStr,
    pub before_count: u32,
    pub after_count: u32,
    /// Systems this one runs after, named as `before`'s are.
    pub after: *const AckeeStr,
    pub queries: *const AckeeQueryInfo,
    pub query_count: u32,
    /// `sizeof(AckeeQueryInfo)` as built by the module.
    pub query_size: u32,
    pub resources: *const AckeeResourceAccess,
    pub resource_count: u32,
    /// `sizeof(AckeeResourceAccess)` as built by the module.
    pub resource_size: u32,
    /// Called once per run (once per piece for a parallel system). Required.
    pub run: Option<unsafe extern "C" fn(context: *const AckeeSystemContext) -> AckeeStatus>,

    // ----- ABI 1.56 -------------------------------------------------------------------------
    // Read only when the module's `abi_minor` is at least [`ACKEE_RULES_MINOR`] and
    // `system_info_size` reaches past it.
    /// One of the engine's own systems (a rule, ADR 0156, named as `before` names them:
    /// `physics`, `water`, ...) that this system runs in place of, in the same stage, or empty.
    /// While the module is loaded the engine's system does not run, and this one takes its
    /// place in the order. An unknown name, another stage's system, a module's system and a
    /// system another module already replaces are refused at load.
    pub replaces: AckeeStr,

    // ----- ABI 1.58 -------------------------------------------------------------------------
    /// What makes it run: an `ACKEE_TRIGGER_*` constant (ADR 0158). A module built before 1.58
    /// declares a shorter entry, which reads as `ACKEE_TRIGGER_EVERY_RUN`.
    pub trigger: u32,
    pub _trigger_reserved: u32,
    /// The trigger's subject: an event's name, or a component named as a query's term is (for
    /// added and removed, a behaviour's name too). Empty for `ACKEE_TRIGGER_EVERY_RUN`.
    pub trigger_subject: AckeeStr,
}

/// What a system's `run` is handed (ABI 1.52).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeSystemContext {
    pub api: *const AckeeApi,
    /// Opaque host state; pass it back to every [`AckeeApi`] function.
    pub host: *mut c_void,
    /// The frame's time, or the fixed step's in `ACKEE_STAGE_FIXED_UPDATE`.
    pub delta_seconds: f32,
    /// The stage it runs in.
    pub stage: u32,
    /// A parallel system's piece of its first query, and how many pieces there are; 0 of 1
    /// for any other.
    pub piece: u32,
    pub piece_count: u32,
}

/// A run of rows of a system's query (ABI 1.52, [`AckeeApi::system_query_next`]): `count`
/// consecutive entities that all pass the query's filters, with one column pointer per fetched
/// term, each pointing at the run's first row. Everything is valid until the next call for the
/// same query, or until `run` returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeChunk {
    pub entities: *const AckeeEntity,
    pub count: u32,
    /// How many pointers `columns` holds.
    pub column_count: u32,
    /// One per fetched term, in term order. A `READ` term's must not be written through.
    pub columns: *const *mut c_void,
    /// Where the first row sits in the whole walk (before filtering): the same at any thread
    /// count, for seeds.
    pub offset: u64,
}

/// The engine's `Transform` as a query column holds it (ABI 1.52): byte for byte the engine's own
/// layout, which pads the translation so the rotation starts on 16 bytes. [`AckeeTransform`]
/// (40 bytes, frozen since 1.0) is what the transform calls pass by value.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeTransformData {
    pub translation: AckeeVec3,
    pub _pad0: f32,
    pub rotation: AckeeQuat,
    pub scale: AckeeVec3,
    pub _pad1: f32,
}

/// A crowd agent as a query's column holds it: the engine's `CrowdAgent` (Phase 67a, ABI 1.52,
/// added before 1.52 shipped). A system names it as the query term `"CrowdAgent"`. Places are
/// on the crowd entity's ground plane, x and z relative to it, as `crowd_agent` gives them.
/// `goal` and `position` may be written (a new goal, or a teleport), and the crowd's next step
/// takes them; the engine owns `crowd` and `slot`, and rewrites `velocity`, `band` and `arrived`
/// every step. Agents are made and removed with the crowd calls (`crowd_agent_add`,
/// `crowd_agent_remove`), never with commands.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeCrowdAgentData {
    /// The crowd's entity.
    pub crowd: AckeeEntity,
    pub position: AckeeVec2,
    pub velocity: AckeeVec2,
    pub goal: AckeeVec2,
    pub radius: f32,
    /// The agent's id in its crowd, as the crowd calls take it.
    pub slot: u32,
    /// 0 near, 1 mid, 2 far.
    pub band: u32,
    /// 1 when within arrival distance of its goal.
    pub arrived: u32,
}

/// Signature of the exported `ackee_module_init` function.
pub type AckeeModuleInitFn = unsafe extern "C" fn(api: *const AckeeApi) -> *const AckeeModuleDesc;

// Layout guarantees shared with the C++ SDK (`sdk/cpp/tests` checks the same values).
const _: () = {
    assert!(size_of::<AckeeEntity>() == 8);
    assert!(size_of::<AckeeVec3>() == 12);
    assert!(size_of::<AckeeQuat>() == 16);
    assert!(size_of::<AckeeTransform>() == 40);
    assert!(size_of::<AckeeTransformData>() == 48);
    assert!(size_of::<AckeeCrowdAgentData>() == 48);
    assert!(std::mem::offset_of!(AckeeCrowdAgentData, position) == 8);
    assert!(std::mem::offset_of!(AckeeCrowdAgentData, goal) == 24);
    assert!(std::mem::offset_of!(AckeeCrowdAgentData, arrived) == 44);
    assert!(std::mem::offset_of!(AckeeTransformData, rotation) == 16);
    assert!(std::mem::offset_of!(AckeeTransformData, scale) == 32);
    assert!(size_of::<AckeeTermInfo>() == 24);
    assert!(size_of::<AckeeCharacterMove>() == 16);
    assert!(size_of::<AckeeRayHit>() == 36);
    assert!(size_of::<AckeeShape>() == 24);
    assert!(size_of::<AckeeShapeHit>() == 40);
    assert!(size_of::<AckeeRagdollState>() == 16);
    assert!(size_of::<AckeeFootState>() == 28);
    assert!(std::mem::offset_of!(AckeeFootState, toe_roll) == 12);
    assert!(std::mem::offset_of!(AckeeFootState, features) == 20);
    assert!(std::mem::offset_of!(AckeeFootState, locked) == 24);
    assert!(size_of::<AckeeWeather>() == 80);
    assert!(std::mem::offset_of!(AckeeWeather, cloud_cover) == 16);
    assert!(std::mem::offset_of!(AckeeWeather, temperature) == 56);
    assert!(std::mem::offset_of!(AckeeWeather, _reserved) == 60);
    assert!(size_of::<AckeeWeatherEvent>() == 32);
    assert!(align_of::<AckeeWeatherEvent>() == 8);
    assert!(std::mem::offset_of!(AckeeWeatherEvent, position) == 4);
    assert!(std::mem::offset_of!(AckeeWeatherEvent, distance) == 16);
    assert!(std::mem::offset_of!(AckeeWeatherEvent, tick) == 24);
    assert!(size_of::<AckeeVec2>() == 8);
    assert!(size_of::<AckeeColor>() == 16);
    assert!(size_of::<AckeeRect>() == 16);
    assert!(size_of::<AckeeSoundSpatial>() == 20);
    assert!(std::mem::offset_of!(AckeeSoundSpatial, rolloff) == 8);
    assert!(std::mem::offset_of!(AckeeSoundSpatial, flags) == 16);
    assert!(std::mem::offset_of!(AckeeTransform, rotation) == 12);
    assert!(std::mem::offset_of!(AckeeTransform, scale) == 28);
    assert!(size_of::<AckeeNavPoint>() == 24);
    assert!(std::mem::offset_of!(AckeeNavPoint, flags) == 12);
    assert!(std::mem::offset_of!(AckeeNavPoint, link) == 16);
    assert!(size_of::<AckeeNavHit>() == 28);
    assert!(std::mem::offset_of!(AckeeNavHit, fraction) == 24);
};

/// Size of an [`AckeeModuleDesc`] built against ABI 1.0–1.2 (everything before `ext`).
#[cfg(target_pointer_width = "64")]
pub const ACKEE_MODULE_DESC_V1_SIZE: usize = 48;
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::offset_of!(AckeeModuleDesc, ext) == ACKEE_MODULE_DESC_V1_SIZE);
    assert!(size_of::<AckeeModuleDesc>() == 56);
    // 48 through ABI 1.29; the 1.30 test table adds 16.
    assert!(std::mem::offset_of!(AckeeModuleExt, test_count) == 48);
    // 64 through ABI 1.51; the 1.52 data, system and resource tables add 48.
    assert!(std::mem::offset_of!(AckeeModuleExt, data_count) == ACKEE_MODULE_EXT_1_51_SIZE);
    assert!(size_of::<AckeeTestInfo>() == 40);
    // 80 through ABI 1.8; the 1.9 `flags` field and its padding add 8 (88 through 1.48), and
    // the 1.49 requirements 16 more.
    assert!(size_of::<AckeeComponentExt>() == 104);
    // A 1.4–1.6 module's entries end where the 1.7 callbacks begin.
    assert!(std::mem::offset_of!(AckeeComponentExt, on_rep_notify) == 56);
    // A 1.7–1.8 module's entries end where `flags` begins.
    assert!(std::mem::offset_of!(AckeeComponentExt, flags) == 80);
    // A 1.9–1.48 module's entries are 88 bytes, the last four of them padding where 1.49's
    // `requirement_count` is: the host reads it only from a 1.49 module.
    assert!(std::mem::offset_of!(AckeeComponentExt, requirement_count) == 84);
    assert!(std::mem::offset_of!(AckeeComponentExt, requirement_size) == 88);
    assert!(std::mem::offset_of!(AckeeComponentExt, requirements) == 96);
    assert!(size_of::<AckeeRequirementInfo>() == 16);
    assert!(size_of::<AckeeFieldExt>() == 88);
    assert!(size_of::<AckeeValue>() == 24);
    assert!(size_of::<AckeeString>() == 16);
    assert!(size_of::<AckeeArray>() == 16);
    assert!(size_of::<AckeeStr>() == 16);
    assert!(size_of::<AckeeEnumValue>() == 16);
    assert!(size_of::<AckeeEnumInfo>() == 24);
    assert!(size_of::<AckeeStructInfo>() == 48);
    assert!(size_of::<AckeeParamInfo>() == 24);
    assert!(size_of::<AckeeFunctionInfo>() == 48);
    assert!(size_of::<AckeeEventInfo>() == 24);
    // ABI 1.21's last entries, where a module built against it reads them, and where 1.22's
    // begin: appending must never move them.
    assert!(std::mem::offset_of!(AckeeApi, consent_get) == 1424);
    assert!(std::mem::offset_of!(AckeeApi, sound_play_at) == ACKEE_API_1_21_SIZE);
    // ABI 1.22's last entry, and where 1.23's begin.
    assert!(std::mem::offset_of!(AckeeApi, debug_line) == 1520);
    assert!(std::mem::offset_of!(AckeeApi, time_set_paused) == ACKEE_API_1_22_SIZE);
    // ABI 1.23's last entry, and where 1.24's begin.
    assert!(std::mem::offset_of!(AckeeApi, asset_state) == 1576);
    assert!(std::mem::offset_of!(AckeeApi, foot_features_set) == ACKEE_API_1_23_SIZE);
    // ABI 1.24's last entry, and where 1.25's begin.
    assert!(std::mem::offset_of!(AckeeApi, foot_state) == 1592);
    assert!(std::mem::offset_of!(AckeeApi, event_bind) == ACKEE_API_1_24_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, audio_bus_volume_set) == ACKEE_API_1_25_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, audio_bus_find) == ACKEE_API_1_26_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, sequence_play) == ACKEE_API_1_27_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, scene_add) == ACKEE_API_1_28_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, achievement_unlock) == ACKEE_API_1_29_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, blackboard_get_bool) == ACKEE_API_1_30_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, vehicle_set_input) == ACKEE_API_1_31_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, sky_set) == ACKEE_API_1_32_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, terrain_biome_at) == ACKEE_API_1_33_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, water_height_at) == ACKEE_API_1_34_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, weather_at) == ACKEE_API_1_35_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, tag_add) == ACKEE_API_1_36_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, world_origin_get) == ACKEE_API_1_37_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, body2d_velocity) == ACKEE_API_1_38_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, ui_rounded_rect) == ACKEE_API_1_39_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, players_set_joining) == ACKEE_API_1_40_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, voice_set_mode) == ACKEE_API_1_40_SIZE + 18 * 8);
    assert!(std::mem::offset_of!(AckeeApi, voice_set_mode) == ACKEE_API_1_41_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, destruction_damage_at) == ACKEE_API_1_41_SIZE + 10 * 8);
    assert!(std::mem::offset_of!(AckeeApi, destruction_damage_at) == ACKEE_API_1_42_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, vat_member_count) == ACKEE_API_1_42_SIZE + 8 * 8);
    assert!(std::mem::offset_of!(AckeeApi, vat_member_count) == ACKEE_API_1_43_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, synth_play) == ACKEE_API_1_43_SIZE + 8 * 8);
    assert!(std::mem::offset_of!(AckeeApi, synth_play) == ACKEE_API_1_44_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, fbik_set_effector) == ACKEE_API_1_44_SIZE + 8 * 8);
    assert!(std::mem::offset_of!(AckeeApi, fbik_set_effector) == ACKEE_API_1_45_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, component_require) == ACKEE_API_1_45_SIZE + 6 * 8);
    assert!(std::mem::offset_of!(AckeeApi, component_require) == ACKEE_API_1_46_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, crowd_agent_count) == ACKEE_API_1_46_SIZE + 4 * 8);
    assert!(std::mem::offset_of!(AckeeApi, crowd_agent_count) == ACKEE_API_1_47_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, net_set_host_migration) == ACKEE_API_1_47_SIZE + 6 * 8);
    assert!(std::mem::offset_of!(AckeeApi, net_set_host_migration) == ACKEE_API_1_48_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, dlc_owned) == ACKEE_API_1_48_SIZE + 20 * 8);
    assert!(std::mem::offset_of!(AckeeApi, dlc_owned) == ACKEE_API_1_49_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, dlc_take_installed) == ACKEE_API_1_49_SIZE + 2 * 8);
    assert!(ACKEE_API_1_50_SIZE == ACKEE_API_1_49_SIZE + 3 * 8);
    // ABI 1.51's entries begin where 1.50's end; its size grows by 8 bytes per call.
    // 2D: the first of 1.51.
    assert!(std::mem::offset_of!(AckeeApi, skeleton2d_event_count) == ACKEE_API_1_50_SIZE);
    // Weather surfaces: after 2D's three.
    assert!(
        std::mem::offset_of!(AckeeApi, weather_deep_snow_resistance) == ACKEE_API_1_50_SIZE + 3 * 8
    );
    // The far field: after the weather's four.
    assert!(std::mem::offset_of!(AckeeApi, data_layer_set) == ACKEE_API_1_50_SIZE + 7 * 8);
    // Materials: after the far field's five.
    assert!(
        std::mem::offset_of!(AckeeApi, material_entity_parameter_set)
            == ACKEE_API_1_50_SIZE + 12 * 8
    );
    // Effects: after the materials' three.
    assert!(std::mem::offset_of!(AckeeApi, fx_channel_write) == ACKEE_API_1_50_SIZE + 15 * 8);
    // Text: after the effects' two.
    assert!(std::mem::offset_of!(AckeeApi, input_composition) == ACKEE_API_1_50_SIZE + 17 * 8);
    // Online: after the text's six.
    assert!(std::mem::offset_of!(AckeeApi, leaderboard_request) == ACKEE_API_1_50_SIZE + 23 * 8);
    // Instruments: after the online calls' seven.
    assert!(std::mem::offset_of!(AckeeApi, cvar_register) == ACKEE_API_1_50_SIZE + 30 * 8);
    // Servers: after the instruments' nine.
    assert!(std::mem::offset_of!(AckeeApi, net_set_groups) == ACKEE_API_1_50_SIZE + 39 * 8);
    // Game rules: after the servers' fourteen.
    assert!(std::mem::offset_of!(AckeeApi, state_machine_start) == ACKEE_API_1_50_SIZE + 53 * 8);
    assert!(std::mem::offset_of!(AckeeApi, ability_grant) == ACKEE_API_1_50_SIZE + 56 * 8);
    assert!(std::mem::offset_of!(AckeeApi, camera_view_target) == ACKEE_API_1_50_SIZE + 64 * 8);
    assert!(std::mem::offset_of!(AckeeApi, rules_join) == ACKEE_API_1_50_SIZE + 69 * 8);
    assert!(std::mem::offset_of!(AckeeApi, record_save) == ACKEE_API_1_50_SIZE + 78 * 8);
    // The mix desk: after the game rules' twenty-seven.
    assert!(std::mem::offset_of!(AckeeApi, audio_control_set) == ACKEE_API_1_50_SIZE + 80 * 8);
    // Splines: after the mix desk's eleven.
    assert!(std::mem::offset_of!(AckeeApi, spline_sample) == ACKEE_API_1_50_SIZE + 91 * 8);
    // Animators: after the splines' three.
    assert!(std::mem::offset_of!(AckeeApi, animation_curve) == ACKEE_API_1_50_SIZE + 94 * 8);
    // Procedural volumes: after the animators' eight.
    assert!(std::mem::offset_of!(AckeeApi, procedural_cells) == ACKEE_API_1_50_SIZE + 102 * 8);
    // Spawning with values: after the procedural volumes' six.
    assert!(std::mem::offset_of!(AckeeApi, prefab_spawn_with) == ACKEE_API_1_50_SIZE + 108 * 8);
    // Cinematics: after spawning with values.
    assert!(std::mem::offset_of!(AckeeApi, sequence_pause) == ACKEE_API_1_50_SIZE + 109 * 8);
    // UI designer (Phase 82).
    assert!(std::mem::offset_of!(AckeeApi, asset_read_text) == ACKEE_API_1_50_SIZE + 120 * 8);
    // Low latency (ADR 0126): after the UI designer's eighteen.
    assert!(
        std::mem::offset_of!(AckeeApi, low_latency_technology) == ACKEE_API_1_50_SIZE + 138 * 8
    );
    assert!(ACKEE_API_1_51_SIZE == ACKEE_API_1_50_SIZE + 143 * 8);
    // ABI 1.52 (Phase 26): eleven calls, from `system_query_next` to `command_despawn`.
    assert!(std::mem::offset_of!(AckeeApi, system_query_next) == ACKEE_API_1_51_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, data_handle) == ACKEE_API_1_51_SIZE + 3 * 8);
    assert!(std::mem::offset_of!(AckeeApi, command_spawn) == ACKEE_API_1_51_SIZE + 7 * 8);
    assert!(ACKEE_API_1_52_SIZE == ACKEE_API_1_51_SIZE + 11 * 8);
    // ABI 1.53: three calls. `pad_steam_input`, then (ADR 0153) `nav_link` and `clock_now`.
    assert!(std::mem::offset_of!(AckeeApi, pad_steam_input) == ACKEE_API_1_52_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, nav_link) == ACKEE_API_1_52_SIZE + 8);
    assert!(std::mem::offset_of!(AckeeApi, clock_now) == ACKEE_API_1_52_SIZE + 2 * 8);
    assert!(ACKEE_API_1_53_SIZE == ACKEE_API_1_52_SIZE + 3 * 8);
    // ABI 1.54 (ADR 0154): eight runtime mesh calls, from `mesh_create` to `mesh_set_of`.
    assert!(std::mem::offset_of!(AckeeApi, mesh_create) == ACKEE_API_1_53_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, mesh_set_of) == ACKEE_API_1_53_SIZE + 7 * 8);
    assert!(ACKEE_API_1_54_SIZE == ACKEE_API_1_53_SIZE + 8 * 8);
    // ABI 1.55 (ADR 0155): three terraforming calls, from `terrain_sculpt` to `terrain_paint`.
    assert!(std::mem::offset_of!(AckeeApi, terrain_sculpt) == ACKEE_API_1_54_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, terrain_paint) == ACKEE_API_1_54_SIZE + 2 * 8);
    assert!(ACKEE_API_1_55_SIZE == ACKEE_API_1_54_SIZE + 3 * 8);
    // ABI 1.56 (ADR 0156): five rule calls, from `rule_count` to `rule_set_enabled`.
    assert!(std::mem::offset_of!(AckeeApi, rule_count) == ACKEE_API_1_55_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, rule_set_enabled) == ACKEE_API_1_55_SIZE + 4 * 8);
    assert!(ACKEE_API_1_56_SIZE == ACKEE_API_1_55_SIZE + 5 * 8);
    // ABI 1.57 (ADR 0157): four schema calls, from `engine_component_count` to `component_field`.
    assert!(std::mem::offset_of!(AckeeApi, engine_component_count) == ACKEE_API_1_56_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, component_field) == ACKEE_API_1_56_SIZE + 3 * 8);
    assert!(ACKEE_API_1_57_SIZE == ACKEE_API_1_56_SIZE + 4 * 8);
    // ABI 1.58 (ADR 0158): three trigger calls, from `event_send` to `system_event`.
    assert!(std::mem::offset_of!(AckeeApi, event_send) == ACKEE_API_1_57_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, system_event) == ACKEE_API_1_57_SIZE + 2 * 8);
    assert!(std::mem::offset_of!(AckeeApi, system_delta) == ACKEE_API_1_58_SIZE);
    assert!(ACKEE_API_1_59_SIZE == ACKEE_API_1_58_SIZE + 8);
    // ABI 1.60 (ADR 0160): six calls, from `terrain_cut_holes` to `terrain_set_xray`.
    assert!(std::mem::offset_of!(AckeeApi, terrain_cut_holes) == ACKEE_API_1_59_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, terrain_set_xray) == ACKEE_API_1_59_SIZE + 5 * 8);
    assert!(ACKEE_API_1_60_SIZE == ACKEE_API_1_59_SIZE + 6 * 8);
    // ABI 1.61 (ADR 0161): nine calls, from `water_fill` to `water_keep_out`.
    assert!(std::mem::offset_of!(AckeeApi, water_fill) == ACKEE_API_1_60_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, water_keep_out) == ACKEE_API_1_60_SIZE + 8 * 8);
    assert!(ACKEE_API_1_61_SIZE == ACKEE_API_1_60_SIZE + 9 * 8);
    // ABI 1.62 (ADR 0162): ten calls, from `road_build` to `world_bounds`.
    assert!(std::mem::offset_of!(AckeeApi, road_build) == ACKEE_API_1_61_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, world_bounds) == ACKEE_API_1_61_SIZE + 9 * 8);
    assert!(ACKEE_API_1_62_SIZE == ACKEE_API_1_61_SIZE + 10 * 8);
    // ABI 1.63 (ADR 0164): seventeen calls, from `lane_add` to `traffic_set_physics`.
    assert!(std::mem::offset_of!(AckeeApi, lane_add) == ACKEE_API_1_62_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, traffic_set_physics) == ACKEE_API_1_62_SIZE + 16 * 8);
    assert!(ACKEE_API_1_63_SIZE == ACKEE_API_1_62_SIZE + 17 * 8);
    // ABI 1.64 (ADR 0165): twenty-two calls, from `place_cast` to `workshop_open`.
    assert!(std::mem::offset_of!(AckeeApi, place_cast) == ACKEE_API_1_63_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, workshop_open) == ACKEE_API_1_63_SIZE + 21 * 8);
    assert!(ACKEE_API_1_64_SIZE == ACKEE_API_1_63_SIZE + 22 * 8);
    // ABI 1.65 (ADR 0166): five calls, from `road_network_load` to `road_network_lanes`.
    assert!(std::mem::offset_of!(AckeeApi, road_network_load) == ACKEE_API_1_64_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, road_network_lanes) == ACKEE_API_1_64_SIZE + 4 * 8);
    assert!(ACKEE_API_1_65_SIZE == ACKEE_API_1_64_SIZE + 5 * 8);
    // ABI 1.66 (ADR 0167): seventeen calls, from `vehicle_set_controls` to `deform_part_off`.
    assert!(std::mem::offset_of!(AckeeApi, vehicle_set_controls) == ACKEE_API_1_65_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, deform_part_off) == ACKEE_API_1_65_SIZE + 16 * 8);
    assert!(ACKEE_API_1_66_SIZE == ACKEE_API_1_65_SIZE + 17 * 8);
    // ABI 1.67: assemblies and liveries.
    assert!(std::mem::offset_of!(AckeeApi, assembly_fit) == ACKEE_API_1_66_SIZE);
    assert!(std::mem::offset_of!(AckeeApi, livery_remove) == ACKEE_API_1_66_SIZE + 28 * 8);
    assert!(size_of::<AckeeApi>() == ACKEE_API_1_66_SIZE + 29 * 8);
    assert!(size_of::<AckeeVehicleControls>() == 24);
    assert!(size_of::<AckeeVehicleTyre>() == 60);
    assert!(size_of::<AckeeTyreCondition>() == 16);
    assert!(size_of::<AckeeDrivetrainData>() == 32);
    assert!(size_of::<AckeeVehicleAidsData>() == 20);
    assert!(size_of::<AckeeVehicleDamageData>() == 16);
    assert!(size_of::<AckeeVehicleDamaged>() == 20);
    assert!(size_of::<AckeeRoutePoint>() == 24);
    assert!(size_of::<AckeeLinePace>() == 24);
    assert!(size_of::<AckeeLinePlace>() == 48);
    assert!(size_of::<AckeeLineNearest>() == 8);
    assert!(size_of::<AckeeDrivingLineData>() == 20);
    assert!(size_of::<AckeeDriverStyle>() == 20);
    assert!(size_of::<AckeeDriverAgentData>() == 40);
    assert!(size_of::<AckeeDeformableDesc>() == 16);
    assert!(size_of::<AckeeDeformPartDesc>() == 24);
    assert!(size_of::<AckeeDeformableData>() == 28);
    assert!(size_of::<AckeeDeformDent>() == 28);
    assert!(size_of::<AckeeDeformPartOff>() == 12);
    assert!(size_of::<AckeeRoadNetworkData>() == 24);
    assert!(size_of::<AckeeNetworkRoad>() == 32);
    assert!(size_of::<AckeeNetworkNode>() == 32);
    assert!(size_of::<AckeePlaceRules>() == 84);
    assert!(size_of::<AckeePlacement>() == 80);
    assert!(size_of::<AckeeSnapPoint>() == 28);
    assert!(size_of::<AckeeGateDesc>() == 32);
    assert!(size_of::<AckeeGateData>() == 40);
    assert!(size_of::<AckeeGatePass>() == 32);
    assert!(size_of::<AckeeGateProgress>() == 40);
    assert!(size_of::<AckeeWorkshopStatus>() == 32);
    assert!(size_of::<AckeeWorkshopItem>() == 16);
    assert!(size_of::<AckeeLaneDesc>() == 20);
    assert!(size_of::<AckeeRoadLanes>() == 36);
    assert!(size_of::<AckeeLanePlace>() == 8);
    assert!(size_of::<AckeeLaneState>() == 48);
    assert!(size_of::<AckeeTrafficDriverDesc>() == 44);
    assert!(size_of::<AckeeTrafficDriverData>() == 56);
    assert!(size_of::<AckeeTrafficStop>() == 12);
    assert!(size_of::<AckeeScheduledRouteData>() == 8);
    assert!(size_of::<AckeeRoadPoint>() == 16);
    assert!(size_of::<AckeeRoadSectionPoint>() == 12);
    assert!(size_of::<AckeeRoadDesc>() == 40);
    assert!(size_of::<AckeeRoadData>() == 16);
    assert!(size_of::<AckeeRoadJunctionData>() == 8);
    assert!(size_of::<AckeeHeightmapDesc>() == 56);
    assert!(size_of::<AckeeGroundArea>() == 48);
    assert!(size_of::<AckeeGroundReport>() == 28);
    assert!(size_of::<AckeeOverlayDesc>() == 48);
    assert!(size_of::<AckeeWaterBodyData>() == 32);
    assert!(size_of::<AckeeInWaterData>() == 16);
    assert!(size_of::<AckeeWaterEventData>() == 8);
    assert!(size_of::<AckeeTunnelData>() == 16);
    assert!(size_of::<AckeeSystemEvent>() == 24);
    assert!(size_of::<AckeePhysicsEventData>() == 8);
    assert!(size_of::<AckeeContactForceEventData>() == 24);
    assert!(size_of::<AckeeNetEventData>() == 8);
    assert!(size_of::<AckeeComponentSchema>() == 16);
    assert!(size_of::<AckeeComponentField>() == 8);
    assert!(size_of::<AckeeVelocityData>() == 24);
    assert!(size_of::<AckeePointLightData>() == 32);
    assert!(size_of::<AckeeSpotLightData>() == 44);
    assert!(size_of::<AckeeDirectionalLightData>() == 40);
    assert!(size_of::<AckeeCameraData>() == 16);
    assert!(size_of::<AckeeTerrainSculpt>() == 48);
    assert!(std::mem::offset_of!(AckeeTerrainSculpt, center) == 12);
    assert!(std::mem::offset_of!(AckeeTerrainSculpt, seed) == 44);
    assert!(size_of::<AckeeSubmesh>() == 12);
    assert!(size_of::<AckeeMaterialDesc>() == 52);
    assert!(std::mem::offset_of!(AckeeMaterialDesc, emissive) == 24);
    assert!(std::mem::offset_of!(AckeeMaterialDesc, uv_scale) == 44);
    assert!(size_of::<AckeeNavLink>() == 40);
    assert!(std::mem::offset_of!(AckeeNavLink, end) == 12);
    assert!(std::mem::offset_of!(AckeeNavLink, kind) == 24);
    assert!(std::mem::offset_of!(AckeeNavLink, cost) == 36);
    assert!(size_of::<AckeeClock>() == 16);
    assert!(std::mem::offset_of!(AckeeClock, utc_offset_seconds) == 8);
    assert!(std::mem::offset_of!(AckeeClock, flags) == 12);
    assert!(size_of::<AckeeChunk>() == 32);
    assert!(size_of::<AckeeSystemContext>() == 32);
    // ABI 1.56 appended `replaces`; a module built before it declares 80 bytes.
    assert!(std::mem::offset_of!(AckeeSystemInfo, replaces) == 80);
    // ABI 1.58 appended the trigger; a module built before it declares 96 bytes.
    assert!(std::mem::offset_of!(AckeeSystemInfo, trigger) == 96);
    assert!(size_of::<AckeeSystemInfo>() == 120);
    assert!(size_of::<AckeeDataInfo>() == 64);
    // ABI 1.59 appended the module's functions; a module built before it declares 112 bytes.
    assert!(std::mem::offset_of!(AckeeModuleExt, function_count) == ACKEE_MODULE_EXT_1_52_SIZE);
    assert!(size_of::<AckeeModuleExt>() == ACKEE_MODULE_EXT_1_52_SIZE + 16);
    assert!(size_of::<AckeeLatencyReport>() == 56);
    assert!(align_of::<AckeeLatencyReport>() == 8);
    assert!(std::mem::offset_of!(AckeeLatencyReport, frame) == 8);
    assert!(std::mem::offset_of!(AckeeLatencyReport, input_to_present_ms) == 16);
    assert!(std::mem::offset_of!(AckeeLatencyReport, gpu_render_ms) == 52);
    assert!(size_of::<AckeeMatchState>() == 16);
    assert!(size_of::<AckeeCellXZ>() == 8);
    assert!(size_of::<AckeeProceduralCell>() == 16);
    assert!(size_of::<AckeeSplineFrame>() == 48);
    assert!(size_of::<AckeeSoundShape>() == 68);
    assert!(std::mem::offset_of!(AckeeSoundShape, outer_gain) == 64);
    assert!(size_of::<AckeeCue>() == 16);
    assert!(size_of::<AckeeShake>() == 44);
    assert!(std::mem::offset_of!(AckeeShake, seed) == 40);
    assert!(size_of::<AckeeCameraModifier>() == 32);
    assert!(std::mem::offset_of!(AckeeCameraModifier, blend_out) == 28);
    assert!(size_of::<AckeePlayerState>() == 36);
    assert!(std::mem::offset_of!(AckeePlayerState, has_team) == 33);
    assert!(size_of::<AckeePersistValue>() == 24);
    assert!(size_of::<AckeeRecordField>() == 40);
    assert!(std::mem::offset_of!(AckeeRecordField, number) == 32);
    assert!(size_of::<AckeeReplayState>() == 32);
    assert!(std::mem::offset_of!(AckeeReplayState, finished) == 28);
    assert!(size_of::<AckeeCvarDesc>() == 32);
    assert!(std::mem::offset_of!(AckeeCvarDesc, flags) == 24);
    assert!(size_of::<AckeeLobbyFilter>() == 48);
    assert!(size_of::<AckeeLobbyQuery>() == 48 * ACKEE_LOBBY_FILTERS_MAX + 16);
    assert!(size_of::<AckeeTextStyle>() == 68);
    assert!(std::mem::offset_of!(AckeeTextStyle, shadow_color) == 52);
    assert!(size_of::<AckeeChannelEvent>() == 32);
    assert!(std::mem::offset_of!(AckeeChannelEvent, strength) == 28);
    assert!(size_of::<AckeeBinding>() == 16);
    assert!(size_of::<AckeeCrowdBands>() == 12);
    assert!(size_of::<AckeeImpostor>() == 24);
    assert!(size_of::<AckeeCrowdAgent>() == 44);
    assert!(std::mem::offset_of!(AckeeCrowdAgent, arrived) == 36);
    assert!(size_of::<AckeeVatMember>() == 32);
    assert!(size_of::<AckeeDestructibleState>() == 16);
    assert!(size_of::<AckeeConnectionEvent>() == 12);
    assert!(size_of::<AckeePlayerInfo>() == 12);
    assert!(size_of::<AckeePlayerEvent>() == 8);
    assert!(size_of::<AckeePadMotion>() == 24);
    assert!(size_of::<AckeeTriggerEffect>() == 20);
    assert!(size_of::<AckeeWorldOrigin>() == 32);
    assert!(size_of::<AckeeTableRef>() == 48);
    assert!(size_of::<AckeeTableCell>() == 24);
    assert!(size_of::<AckeeSmartSlot>() == 32);
    assert!(size_of::<AckeeWeatherSample>() == 44);
    assert!(size_of::<AckeeStormCell>() == 36);
    assert!(size_of::<AckeeStorm>() == 24);
    assert!(size_of::<AckeeSeason>() == 12);
    assert!(size_of::<AckeeScatterPoint>() == 20);
    assert!(size_of::<AckeeVehicleInput>() == 16);
    assert!(size_of::<AckeeVehicleState>() == 24);
    assert!(size_of::<AckeeVehicleWheel>() == 44);
    assert!(size_of::<AckeeQueryItem>() == 16);
};

/// The size of [`AckeeApi`] as ABI 1.21 laid it out, which is where the 1.22 entries begin: a
/// module built against 1.21 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_21_SIZE: usize = 1448;

/// The size of [`AckeeApi`] as ABI 1.22 laid it out, which is where the 1.23 entries begin: a
/// module built against 1.22 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_22_SIZE: usize = 1528;

/// The size of [`AckeeApi`] as ABI 1.23 laid it out, which is where the 1.24 entries begin: a
/// module built against 1.23 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_23_SIZE: usize = 1584;

/// The size of [`AckeeApi`] as ABI 1.24 laid it out, which is where the 1.25 entries begin: a
/// module built against 1.24 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_24_SIZE: usize = 1600;

/// The size of [`AckeeApi`] as ABI 1.25 laid it out, which is where the 1.26 entries begin: a
/// module built against 1.25 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_25_SIZE: usize = 1648;

/// The size of [`AckeeApi`] as ABI 1.26 laid it out, which is where the 1.27 entries begin: a
/// module built against 1.26 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_26_SIZE: usize = 1696;

/// The size of [`AckeeApi`] as ABI 1.27 laid it out, which is where the 1.28 entries begin: a
/// module built against 1.27 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_27_SIZE: usize = 1776;

/// The size of [`AckeeApi`] as ABI 1.28 laid it out, which is where the 1.29 entries begin: a
/// module built against 1.28 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_28_SIZE: usize = 1848;

/// The size of [`AckeeApi`] as ABI 1.29 laid it out, which is where the 1.30 entries begin: a
/// module built against 1.29 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_29_SIZE: usize = 1888;

/// The size of [`AckeeApi`] as ABI 1.30 laid it out, which is where the 1.31 entries begin: a
/// module built against 1.30 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_30_SIZE: usize = 2016;

/// The size of [`AckeeApi`] as ABI 1.31 laid it out, which is where the 1.32 entries begin: a
/// module built against 1.31 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_31_SIZE: usize = 2216;

/// The size of [`AckeeApi`] as ABI 1.32 laid it out, which is where the 1.33 entries begin: a
/// module built against 1.32 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_32_SIZE: usize = 2240;

/// The size of [`AckeeApi`] as ABI 1.33 laid it out, which is where the 1.34 entries begin: a
/// module built against 1.33 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_33_SIZE: usize = 2272;

/// The size of [`AckeeApi`] as ABI 1.34 laid it out, which is where the 1.35 entries begin: a
/// module built against 1.34 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_34_SIZE: usize = 2288;

/// The size of [`AckeeApi`] as ABI 1.35 laid it out, which is where the 1.36 entries begin: a
/// module built against 1.35 reads nothing past it.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_35_SIZE: usize = 2328;

/// The size of [`AckeeApi`] as ABI 1.36 laid it out, which is where the 1.37 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_36_SIZE: usize = 2368;

/// The size of [`AckeeApi`] as ABI 1.37 laid it out, which is where the 1.38 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_37_SIZE: usize = 2536;

/// The size of [`AckeeApi`] as ABI 1.38 laid it out, which is where the 1.39 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_38_SIZE: usize = 2552;

/// The size of [`AckeeApi`] as ABI 1.39 laid it out, which is where the 1.40 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_39_SIZE: usize = 2632;

/// The size of [`AckeeApi`] as ABI 1.40 laid it out, which is where the 1.41 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_40_SIZE: usize = 2728;

/// The size of [`AckeeApi`] as ABI 1.41 laid it out, which is where the 1.42 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_41_SIZE: usize = 2872;

/// The size of [`AckeeApi`] as ABI 1.42 laid it out, which is where the 1.43 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_42_SIZE: usize = 2952;

/// The size of [`AckeeApi`] as ABI 1.43 laid it out, which is where the 1.44 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_43_SIZE: usize = 3016;

/// The size of [`AckeeApi`] as ABI 1.44 laid it out, which is where the 1.45 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_44_SIZE: usize = 3080;

/// The size of [`AckeeApi`] as ABI 1.45 laid it out, which is where the 1.46 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_45_SIZE: usize = 3144;

/// The size of [`AckeeApi`] as ABI 1.46 laid it out, which is where the 1.47 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_46_SIZE: usize = 3192;

/// The size of [`AckeeApi`] as ABI 1.47 laid it out, which is where the 1.48 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_47_SIZE: usize = 3224;

/// The size of [`AckeeApi`] as ABI 1.48 laid it out, which is where the 1.49 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_48_SIZE: usize = 3272;

/// The size of [`AckeeApi`] as ABI 1.49 laid it out, which is where the 1.50 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_49_SIZE: usize = 3432;

/// The size of [`AckeeApi`] as ABI 1.50 laid it out, which is where the 1.51 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_50_SIZE: usize = 3456;

/// The size of [`AckeeModuleExt`] through ABI 1.51, which is where its 1.52 tables begin: the
/// host reads them only from a module whose `struct_size` reaches past it.
pub const ACKEE_MODULE_EXT_1_51_SIZE: usize = 64;

/// The size of [`AckeeApi`] as ABI 1.51 laid it out, which is where the 1.52 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_51_SIZE: usize = 4600;

/// The size of [`AckeeApi`] as ABI 1.52 laid it out, which is where the 1.53 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_52_SIZE: usize = 4688;

/// The size of [`AckeeApi`] as ABI 1.53 laid it out, which is where the 1.54 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_53_SIZE: usize = 4712;

/// The size of [`AckeeApi`] as ABI 1.54 laid it out, which is where the 1.55 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_54_SIZE: usize = 4776;

/// The size of [`AckeeApi`] as ABI 1.55 laid it out, which is where the 1.56 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_55_SIZE: usize = 4800;

/// The size of [`AckeeApi`] as ABI 1.56 laid it out, which is where the 1.57 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_56_SIZE: usize = 4840;

/// The size of [`AckeeModuleExt`] as ABI 1.52 laid it out, which is where 1.59's fields begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_MODULE_EXT_1_52_SIZE: usize = 112;

/// The size of [`AckeeApi`] as ABI 1.57 laid it out, which is where the 1.58 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_57_SIZE: usize = 4872;

/// The size of [`AckeeApi`] as ABI 1.58 laid it out, which is where the 1.59 entry begins.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_58_SIZE: usize = 4896;

/// The size of [`AckeeApi`] as ABI 1.59 laid it out, which is where the 1.60 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_59_SIZE: usize = 4904;

/// The size of [`AckeeApi`] as ABI 1.60 laid it out, which is where the 1.61 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_60_SIZE: usize = 4952;

/// The size of [`AckeeApi`] as ABI 1.61 laid it out, which is where the 1.62 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_61_SIZE: usize = 5024;

/// The size of [`AckeeApi`] as ABI 1.62 laid it out, which is where the 1.63 entries begin.
#[cfg(target_pointer_width = "64")]
pub const ACKEE_API_1_62_SIZE: usize = 5104;
/// The size of [`AckeeApi`] in ABI 1.66.
pub const ACKEE_API_1_66_SIZE: usize = 5592;
/// The size of [`AckeeApi`] in ABI 1.65.
pub const ACKEE_API_1_65_SIZE: usize = 5456;
/// The size of [`AckeeApi`] in ABI 1.64.
pub const ACKEE_API_1_64_SIZE: usize = 5416;
/// The size of [`AckeeApi`] in ABI 1.63.
pub const ACKEE_API_1_63_SIZE: usize = 5240;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_version_round_trips() {
        let v = ackee_api_packed_version();
        assert_eq!(v >> 16, ACKEE_API_VERSION_MAJOR);
        assert_eq!(v & 0xFFFF, ACKEE_API_VERSION_MINOR);
    }

    #[test]
    fn property_constants_match_reflection() {
        // Keep in sync with ackee_reflect::PropertyType (checked there via from_raw).
        assert_eq!(ACKEE_PROPERTY_BOOL, 1);
        assert_eq!(ACKEE_PROPERTY_QUAT, 9);
    }
}
