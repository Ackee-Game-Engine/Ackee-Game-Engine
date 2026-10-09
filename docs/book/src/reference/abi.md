# The C ABI and versioning

Gameplay modules never link against the engine. When the engine loads a module, it calls the
module's `ackee_module_init` with a table of C function pointers (`AckeeApi`). The module
registers its component types in return. The SDKs hide this, but it explains the rules below.

## Why a C ABI

A plain C interface is the only one that MSVC, Clang, GCC and Rust all agree on. Because of it:

- a module built with any supported compiler, in C++20, 23 or 26, loads into the same engine;
- the engine and the game are built separately, so a gameplay change never recompiles the engine;
- modules can be unloaded and reloaded while the game runs.

Only handles (entities are generational indices), plain structs and function pointers cross the
boundary. The engine checks every handle, so a stale entity makes a call return an error
instead of crashing. Rust panics and C++ exceptions are caught on their own side of the
boundary and logged.

## Versions

The API version is `major.minor` (currently **1.34**). A module records the version it was built
against:

- the **major** version must match the engine's exactly;
- the engine's **minor** version must be at least the module's.

Minor versions only ever *append* functions to the end of the table and never change existing
ones, so modules built against earlier minors keep working with a newer engine. Three test
modules written by hand against frozen layouts check this: `test_modules/probe_abi_1_1` (the 1.1
description and the first entries of the table), `test_modules/probe_abi_1_21` (a 1.21
description with its extension pointer left null, a table it knows to be 1,448 bytes long, and
the 1.21 consent calls read from where 1.21 put them), `test_modules/probe_abi_1_22` (a 1.22
description, a table of 1,528 bytes, and `input_key_label` and `debug_line` called where 1.22 put
them) and `test_modules/probe_abi_1_23` (a 1.23 description, a table of 1,584 bytes, and
`time_paused`, `time_scale` and `asset_state` called where 1.23 put them). `ackee_script_api`
asserts at compile time that 1.22's entries begin where 1.21's table ended
(`ACKEE_API_1_21_SIZE`), 1.23's where 1.22's ended (`ACKEE_API_1_22_SIZE`), 1.24's where
1.23's ended (`ACKEE_API_1_23_SIZE`) 1.25's where 1.24's ended (`ACKEE_API_1_24_SIZE`), 1.26's where 1.25's ended (`ACKEE_API_1_25_SIZE`) 1.27's where 1.26's ended (`ACKEE_API_1_26_SIZE`) 1.28's where 1.27's ended (`ACKEE_API_1_27_SIZE`) 1.29's where 1.28's ended (`ACKEE_API_1_28_SIZE`), 1.30's where 1.29's ended (`ACKEE_API_1_29_SIZE`), 1.31's where 1.30's ended (`ACKEE_API_1_30_SIZE`) 1.32's where 1.31's ended (`ACKEE_API_1_31_SIZE`) 1.33's where 1.32's ended (`ACKEE_API_1_32_SIZE`) and 1.34's where 1.33's ended (`ACKEE_API_1_33_SIZE`).

Key codes (`ACKEE_KEY_*`) are appended the same way, without a minor of their own: an engine
that does not know a code reports that key as never down or pressed. Codes 52 to 56 (`Backquote`,
the key left of 1, then `Minus`, `Equal`, `Period` and `F1`) came during 1.16, for a text line
typed a key at a time such as a game's developer console. Keys are physical: `Backquote` is the
key in that place whatever the layout prints on it.

The data a module hands back (its description, components and fields) can't grow the same way,
because the module owns those arrays. Their 1.2 layout is frozen. Since 1.3 the module
description ends with a pointer to extension tables that record their own sizes, and new module
data (such as `on_fixed_tick`) goes there. There are three: `AckeeModuleExt` (per module: the
component extensions, enums and structs), `AckeeComponentExt` (per component: `on_fixed_tick`,
the field extensions, functions, events, the 1.7 network callbacks and the 1.9 flags) and
`AckeeFieldExt` (per
property: flags, element and type names, ranges and other metadata). The SDKs fill them in for
you.

Since 1.4 those tables also carry property metadata, enums, structs, functions and events, and
properties can be strings and arrays. Their contents live in buffers from the engine's allocator
(`string_assign`, `array_resize`), so either side can write them and the other can free them.
Function arguments and results cross the boundary as `AckeeValue`, a tagged union.

| Version | Added |
|---|---|
| 1.0 | Entities, transforms, input keys, logging, time, component registration and reflection |
| 1.1 | Names, globals, input actions and axes, physics, sounds, status text, prefabs, save/load |
| 1.2 | Mouse, seeded random numbers, UI drawing, particles, skeletal and sprite animation, profiling scopes |
| 1.3 | `on_fixed_tick`, fixed tick and step length, local transforms, parents and children; extension tables |
| 1.4 | String, array, enum, struct, entity, asset and matrix properties with metadata; functions and events; calling functions and reading and writing fields of other components |
| 1.5 | Forces and torques, impulses at a point, angular velocity, collision-layer masks for rays and overlaps, shape casts, joint positions and motor targets |
| 1.6 | Ragdolls: mode, state, impulses on bones, strength, bone transforms and numbers, getting up, and rays that name the bone hit |
| 1.7 | Networking: role, authority, ownership and handing entities over, networked prefab spawns, RPC calls; `on_rep_notify`, `on_client_connected` and `on_client_disconnected` callbacks |
| 1.8 | Terrain: the height, normal and dominant splat layer (with its name) of the ground under a point |
| 1.9 | Threads: a flags field in the component extension table, whose first flag lets a type's `on_tick` and `on_fixed_tick` run on several threads at once ([Threads](../threads.md)) |
| 1.10 | Rendering: a physical camera's focus distance and exposure compensation, and the global material parameters, set and read |
| 1.11 | Options menus: graphics settings read and written by name, the render scale among them, and the window's resolution. Phase 22's upscalers, Ray Reconstruction, frame generation and dynamic resolution are more names on the same two calls, with no minor of their own ([Upscaling and frame generation](../upscaling.md#from-gameplay)) |
| 1.12 | First-person games: raw mouse motion and capturing the mouse, whether a save slot is filled and what its globals hold without loading it, and quitting |
| 1.13 | Games with a front end: player settings, kept between runs apart from any save, and reloading the startup scene |
| 1.14 | Characters: animation-graph parameters (as `AckeeValue`) and machine states, the clip events an entity's graph fired (polled by count and index, standing until that graph is evaluated again), rigs (inverse kinematics, targets on another entity's socket, look-at, foot placement), socket transforms in world space, blendshape weights by target name, ARKit face weights and performances, character variants, and the world's wind (`wind_set`, `wind_get`), which is one vector for every groom and every garment |
| 1.15 | The weather and the clock: the whole state read and set as one `AckeeWeather` (`weather_get`, `weather_set`), `*.weather.ron` presets by name, the time of day, the sun's direction, this step's weather events (polled by count and index, as the clip events are), and looping sounds with their volume and their stop. The three setters are **authority only**: on a client they answer `false` and warn, because the server owns the weather. See [Weather and time of day](../weather.md#from-gameplay) |

| 1.16 | Games with more than one level: `scene_load` replaces the scene with another scene file at the end of the frame, carrying over the globals the new file does not name, and makes that file the one `scene_reload` puts back |
| 1.17 | Gamepads and the mouse wheel: pad buttons (down, pressed, released), axes and sticks with their deadzones (`pad_set_deadzones`), rumble, the pad count and each pad's family, the device the player last touched, the names of an input map's bindings for prompts (`input_binding_name`), and this frame's wheel (`mouse_wheel`). Pad 0 is the player's (the one used last); 1 to 8 are slots. See [Input](../input.md#gamepads) and [ADR 0056](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0056-gamepads-and-the-mouse-wheel.md) |
| 1.18 | Navigation: an agent type by name (`nav_agent`), paths written into `AckeeNavPoint`s with the off-mesh links they take (kind and entity), the nearest point on the mesh, a seeded random point, a raycast along the floor (`AckeeNavHit`), the floor's height, area ids and per-agent costs, links switched on and off, rebuilds of a box after the frame's despawns, the navigation's version and whether a path went stale. Reads are safe in a parallel tick. See [Navigation](../navigation.md) and [ADR 0055](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0055-navigation-meshes.md) |
| 1.19 | Reverb on a mixer bus: `sound_set_reverb(bus, mix, feedback, damping, pre_delay, seconds)` takes an `ACKEE_BUS_*` bus from the scene's reverb zones and eases it to new settings, `sound_clear_reverb(bus, seconds)` hands it back; both queue at the end of the frame, are recorded in the game report and are refused in a parallel tick. The SDKs add `Bus`, `Reverb` and the engine's presets. See [Audio](../audio.md#reverb) and [ADR 0060](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0060-bus-reverb-and-dark-lights.md) |
| 1.20 | The window's mode and the monitors: `window_mode_get` and `window_mode_set` (`AckeeWindowMode`: an `ACKEE_WINDOW_*` mode -- windowed, borderless window, borderless fullscreen, exclusive fullscreen -- a monitor or `ACKEE_MONITOR_CURRENT`, a size and a refresh), `monitor_count` and `monitor_get` (`AckeeMonitor` with `ACKEE_MONITOR_PRIMARY` and `ACKEE_MONITOR_HAS_WINDOW`, and the monitor's own name), `display_mode_count` and `display_mode_get` (`AckeeDisplayMode`, each size and refresh once). A request applies at the end of the frame; without a window every call answers false or zero; the request is refused in a parallel tick. The SDKs add `WindowMode`, `Monitor`, `DisplayMode` and `WindowState`. See [ADR 0073](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0073-window-modes-and-monitors.md) |
| 1.21 | Consent: `consent_get(kind)` answers `ACKEE_CONSENT_GRANTED`, `ACKEE_CONSENT_REFUSED` or `ACKEE_CONSENT_UNSET` for `ACKEE_CONSENT_CRASH_REPORTS` or `ACKEE_CONSENT_TELEMETRY`; `consent_set(kind, granted)` records the player's answer in their settings (`privacy.crash_reports`, `privacy.telemetry`), acted on from the end of the frame and refused in a parallel tick; `crash_reports_pending()` counts the reports earlier runs left. The SDKs add `Sharing` and `Consent`. See [Logs, crash reports and telemetry](../crash-reports.md) and [ADR 0074](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0074-crash-reports-and-telemetry.md) |
| 1.22 | What a shipped game needs from the engine for its players (Phase 31). Positional sounds: `sound_play_at(path, position, volume, spatial)` returns a handle and plays a sound heard from the active camera, panned by side and quieter with distance (`AckeeSoundSpatial`: a minimum and maximum distance, `ACKEE_ROLLOFF_INVERSE` or `ACKEE_ROLLOFF_LINEAR`, a bus, `ACKEE_SOUND_LOOP`); `sound_attach(handle, entity)` makes it follow an entity. Fonts and text: `ui_font(path)` loads a font file (`ACKEE_FONT_DEFAULT` is Hack with the project's `[ui] fonts` after it), `ui_text_box` draws kerned text broken at `\n` and wrapped at a width, `ui_measure_text` measures it the same way, and `ui_set_clip` clips what is drawn after it. Typed text: `input_text` (this frame's text from the keyboard and the IME, recorded in format 3), `input_text_capture(on)` (the IME, off unless a text field asks), `input_key_label(key)` (what the player's layout prints on a key). `debug_line(from, to, color, on_top)` draws a line this frame. The sounds, the clip and the lines are refused in a parallel tick. The SDKs add `Spatial`, `Rolloff`, `Font`, the debug shapes (`debug_box`, `debug_sphere`, `debug_capsule`, `debug_arrow`) and, without an ABI change, `ease`. See [Audio](../audio.md), [In-game UI](../ui.md), [Input](../input.md) and [Profiling](../profiling.md) |
| 1.23 | Holding still and loading ahead (Phase 32). `time_set_paused(paused)` stops the game's clock from the next frame on -- `dt` is zero, no fixed ticks run, and physics, animators, particles, weather, wind, hair and cloth hold still -- and `time_set_scale(scale)` runs it at a multiple of real time in [0, 100], the fixed tick keeping its length; both answer `ACKEE_ERROR` in a network session and in a parallel tick, and `time_paused`, `time_scale` and `time_real_delta` (the frame's real seconds, for a pause menu) read them. `time_elapsed` is the game's clock and stands still while paused. `asset_preload(path)` decodes an asset and what it names (a prefab, a scene, a character, a material file, a model or an image) on the engine's I/O workers into its cache; `asset_state(path)` answers `ACKEE_ASSET_NONE`, `ACKEE_ASSET_LOADING`, `ACKEE_ASSET_READY` or `ACKEE_ASSET_FAILED`. A spawn of something preloading waits for it; preloads are kept until the scene that asked is replaced. The SDKs add `AssetState` and `preload_progress` over a list. See [Pausing, slow motion and preloading](../gameplay-api.md#pausing-slow-motion-and-preloading) |
| 1.24 | Feet that stay put (Phase 35). `foot_features_set(entity, foot, features, enabled)` turns `ACKEE_FOOT_LOCK` (a planted foot pinned where it landed until the animation lifts it), `ACKEE_FOOT_TOE_ROLL` (the foot pivoting onto its ball where the heel is above the ground under the toes) and `ACKEE_FOOT_STRIDE_WARP` (the stride scaled to the speed the character moves at over its root motion's) on or off for the foot on the leg `foot` names, or for every foot when the name is empty; it fails, changing nothing, for an entity with no rig, a foot it has not got, unknown bits, and toe roll on a named foot without toes. `foot_state(entity, foot, out)` fills an `AckeeFootState`: whether the foot is pinned and where, how far it rolled onto its ball, its stride ratio and its features. All three act while foot placement is on. The SDKs add `FootFeatures` and `FootState`. See [Rigs and IK](../rigs-and-ik.md#feet-that-stay-put) |
| 1.25 | Listening across entities (Phase 37f). `event_bind(source, event, listener, component, function)` binds a function of a script component on `listener` to an event a component of `source` emits; each time it is emitted the function is called with its arguments at the start of the next update, after the source entity's own listeners, and the bindings of one event in the order they were made. Binding again does nothing, and a binding ends when either entity is despawned; every entity also raises `Destroyed` as it goes. `event_unbind` ends one. `component_has`, `component_add` and `component_remove` find, add and remove script components by type name (adding and removing when the callback returns), and `entities_with_component(component, out, capacity)` lists the entities holding one, oldest first, returning how many there are. The SDKs add `bind_event`, `unbind_event`, `has_component`, `add_component`, `remove_component` and `entities_with`. See [Visual scripting](../visual-scripting.md#nodes) |
| 1.26 | Ready to ship (Phase 39). `audio_bus_volume_set(bus, volume)` sets a bus's volume and keeps it in the player's settings, so it is set again at the next start; `audio_bus_volume_get(bus)` reads it (1 until set). `overlap_sphere(center, radius, mask, out, capacity)`, `overlap_box(center, half_extents, rotation, mask, ...)` and `overlap_capsule(center, half_height, radius, rotation, mask, ...)` list the entities with solid colliders on the mask's layers a shape overlaps, now, without a sensor or a step, each once in entity order, returning how many there are. `character_resize(entity, half_height)` crouches a character's capsule or stands it up, keeping its feet in place, and refuses to grow into a ceiling. The SDKs add `set_bus_volume`, `bus_volume`, `overlap_sphere`, `overlap_box`, `overlap_capsule` and `resize_character`. Saves are written so they can't be half written, with the project's `save_version` read back by `save_peek(slot, "@version")`; that needs no new call. See [Physics](../physics.md#queries) and [Audio](../audio.md#buses) |
| 1.27 | Sound design (Phase 40). `audio_bus_find(name)` gives a bus's number, the project's own `[[audio.bus]]` included, for every call that takes a bus (-1 for none). `audio_bus_filter_set(bus, low_pass, high_pass, seconds)` and `sound_filter_set(handle, low_pass, high_pass, seconds)` filter a bus or a loop. `audio_snapshot_blend(name, weight, seconds)` blends one of the project's snapshots (an error for a name it has none of). `sound_container_play(path, volume)` and `sound_container_play_at(path, position, volume)` play a `*.sound.ron` container's voice and return its handle. `music_play(path, quantize, fade)`, `music_stinger(path, quantize, volume)`, `music_intensity_set(value, seconds)` and `music_stop(quantize, fade)` drive `*.music.ron` tracks on the beat (`ACKEE_QUANTIZE_NOW`, `_BEAT`, `_BAR`). The SDKs add `find_bus`, `set_bus_filter`, `blend_snapshot`, `set_sound_filter`, `play_container`, `play_container_at`, `play_music`, `music_stinger`, `set_music_intensity` and `stop_music`; occlusion, Doppler and impact sounds need no call. See [Audio](../audio.md#the-projects-mix) |
| 1.28 | Sequences, property clips and montages (Phase 42). `sequence_play(path)` starts a `*.sequence.ron` on the next fixed tick and returns its handle (0 when it does not load); `sequence_stop(handle)` stops it, leaving what its `stop` setting says; `sequence_time(handle)` is the seconds into it, negative once it has stopped. `property_clip_play(entity, path)` plays a `*.propclip.ron` on an entity from its start and `property_clip_stop(entity)` stops it where it is. `montage_play(entity, slot, montage, section)` plays a montage -- a `*.montage.ron` path or a clip's name -- into a slot of the entity's animation graph, from a section if one is named, and returns its id (0 for an entity with no graph); one already in the slot is interrupted. `montage_stop(entity, slot, seconds)` eases it out, `montage_jump(entity, slot, section)` jumps it to a section, and `montage_state(entity, id)` says where it is (`ACKEE_MONTAGE_UNKNOWN`, `_PLAYING`, `_COMPLETED`, `_INTERRUPTED`, `_STOPPED`). The SDKs add `play_sequence`, `stop_sequence`, `sequence_time`, `play_property_clip`, `stop_property_clip`, `play_montage`, `stop_montage`, `jump_montage` and `montage_state`. See [Sequences](../sequences.md) |
| 1.29 | Additive scenes and scene changes (Phase 43). `scene_add(path)` adds a scene's entities at the end of the frame, their authored ids in a namespace of the scene's own, and returns its handle (0 for an empty path, a full world, or on a networked client); `scene_remove(handle)` takes exactly them away at the end of a frame; `scene_added_state(handle)` is `ACKEE_SCENE_NONE`, `_PENDING` or `_LOADED`. `scene_change(path)` replaces the scene once it has preloaded, the scene playing now running on until then, and `scene_change_progress()` is how far it got, 0 to 1 and never going back (negative with no change in progress). The SDKs add `add_scene`, `remove_scene`, `added_scene`, `change_scene` and `scene_change_progress`. See [Streaming worlds](../streaming.md) |
| 1.30 | Platform services, lobbies, the relay and tests (Phase 44). `achievement_unlock`, `achievement_unlocked`, `stat_set`, `stat_get`, `leaderboard_submit`, `presence_set` and `overlay_active` reach the store the game was started from, or none; what gameplay unlocks, sets and submits is recorded by the engine and written into the game report whatever the store said. `lobby_create`, `lobby_join`, `lobby_leave`, `lobby_invite` and `lobby_take_invite` gather players; `net_host_relay` and `net_join_relay` start a session over the store's relay at the end of the frame. `test_fail` and `test_pass` report from a test component, which `AckeeModuleExt::tests` (`AckeeTestInfo`: name, component, scene, replay, frames) lists. The SDKs add the same names, `check`, `#[ackee::test]` and `ACKEE_TEST`. See [Platform services](../platform-services.md) and [Testing a game](../testing.md) |
| 1.31 | Blackboards, behaviour trees, perception and environment queries (Phase 45). `blackboard_get_*` and `blackboard_set_*` (bool, int, float, vector, entity, name), `blackboard_clear` and `blackboard_is_set` read and write an agent's typed keys, which trees, perception and every language see the same step; a key read or written as another type is refused. `behaviour_start`, `behaviour_set_running` and `behaviour_running` run a `*.behaviour.ron` tree on the fixed step; `behaviour_task` names the external task it waits on and `behaviour_finish_task` ends it. `perception_noise` and `perception_damage` make what agents hear and feel; `perception_target`, `perception_sense` (`ACKEE_SENSE_*`) and `perception_forget` read and clear what they remember. `env_query` runs a `*.query.ron` and writes its points best first (`AckeeQueryItem`). The SDKs add the same names. See [Behaviour trees and perception](../behaviour.md) |
| 1.32 | Vehicles (Phase 46). `vehicle_set_input` (`AckeeVehicleInput`: throttle, brake, steer, handbrake) sets what a chassis with a `vehicle` section is asked to do from the next physics step; `vehicle_state` (`AckeeVehicleState`: gear, rpm, speed, steer, wheel count, wheels on the ground) and `vehicle_wheel` (`AckeeVehicleWheel`: pose, suspension length, slip, load, contact, sliding) read what the last step made of it. The SDKs add the same names. See [Vehicles](../vehicles.md) |
| 1.33 | The sky (Phase 50). `sky_set` swaps the sky (an image or a `*.sky.ron`, an empty name for none) at the end of the frame; `sky_blend` crossfades to another over seconds; `sky_rotation` turns the sky and its lighting around +Y in degrees; `sky_exposure` scales them by stops over the scene's `sky_intensity`. The SDKs add the same names. See [Skies](../skies.md) |
| 1.34 | Procedural terrain (Phase 51). `terrain_biome_at` gives the biome under a world point (its index in the terrain's biome map and its name, or -1 where no terrain with a biome map is under it); `terrain_scatter_near` gives the points a terrain's runtime scatter layer places within a radius, nearest first, as positions on the ground with a yaw and a scale (`AckeeScatterPoint`). The SDKs add the same names. See [Procedural terrain](../terrain-generation.md) |
| 1.35 | Water (Phase 52). `water_height_at` gives the surface over a world point, waves included; `water_depth_at` how deep the water is there; `water_flow_at` the water's velocity at the surface (a river's flow and the waves' orbit) -- each false where there is no water. `buoyancy_set` changes a floating body's density and drag; `in_water` says whether an entity is in the water (a swimmer swimming, a floating body touching it, anything else with its origin under the surface). The SDKs add the same names. See [Water](../water.md) |
| 1.36 | The weather over the world (Phase 53). `weather_at` gives the weather at a world point (`AckeeWeatherSample`: cloud cover and type, precipitation and its kind, temperature, humidity, wind, fog, lightning and visibility) — the global weather with the volumes, the storms and the climate there; `weather_storm_spawn` starts a storm cell (`AckeeStormCell`) and returns its id; `weather_storms` lists them (`AckeeStorm`); `weather_forecast_set` plays a `*.forecast.ron` or stops one; `season_get` gives the season (`AckeeSeason`, `ACKEE_SEASON_*`). `ACKEE_PRECIPITATION_SLEET`, `_HAIL`, `_DUST` and `_ASH` join rain and snow. The SDKs add the same names. See [Weather over the world](../weather-map.md) |
| 1.37 | Gameplay frameworks (Phase 54). `tag_add`, `tag_remove` and `tag_has` give, take and test gameplay tags (a parent matches the tags under it); `attribute_get`, `attribute_base` and `attribute_set_base` read an attribute's value (base, adds, multiplies or an override, in a fixed order) and base; `effect_apply`, `effect_remove` and `effect_settle` apply a `*.effect.ron` (predicted or not), take it away, and keep or roll back a prediction; `table_get` (`AckeeTableRef`, `AckeeTableCell`, `ACKEE_CELL_*`), `table_text`, `table_rows` and `table_row_key` read `*.table.ron` cells and rows; `smart_object_find` (`AckeeSmartSlot`), `smart_object_claim` and `smart_object_release` find, claim and let go of smart-object slots by tag query; `input_context_push`, `input_context_pop`, `input_vector`, `input_rebind` and `input_rebind_reset` drive input contexts and a player's bindings. The SDKs add the same names. See [Gameplay frameworks](../gameplay-frameworks.md) |
| 1.38 | A floating origin (Phase 55). `world_origin_get` gives where the world's origin is, absolute metres in `f64`, and how many times it has moved (`AckeeWorldOrigin`); `world_origin_rebase` moves the world at the end of the frame so the origin is at an absolute position (refused in networked play). Positions everywhere else stay `f32`, relative to the origin. The SDKs add the same names. See [Large worlds](../large-worlds.md) |
| 1.39 | 2D (Phase 58). `body2d_velocity`, `body2d_set_velocity` and `body2d_impulse` for a 2D body (the turn in `z`); `raycast_2d` in the plane, answering a tilemap's outline with the tilemap's entity; `character2d_move` (`ACKEE_MOVE2D_MOVED`, `ACKEE_MOVE2D_GROUNDED`); `tile_get` (`ACKEE_NO_TILE` for an empty cell), `tile_set` (`ACKEE_NO_TILE` erases and retiles the neighbours) and `tile_paint_terrain`; `skeleton2d_play`; `light2d_set`. The SDKs add the same names; graph nodes under 2D. See [Tilemaps, 2D physics and 2D lights](../two-d.md) |

### Engine events are polled, not delivered

Two things the engine does reach native components as a count and an index rather than as a
callback: the clip events an animation graph fired (1.14) and the weather events of a fixed step
(1.15). A callback would have to be pushed at gameplay in whatever language it is written and in
whatever order the schedule happens to run, so the order two modules saw the same footstep in
would be the order their types were loaded in; a count and an index are the same in every
language and the same on every run, which is what a replay and a `--simulate` run are made of.

The weather has a second reason: it happens to the world rather than to an entity, so there is no
entity to call a callback *on*. Graph components do get `event.WeatherChanged` and
`event.Lightning` nodes, because a graph is attached to an entity and the engine can deliver to
whichever ones handle them — see [Visual scripting](../visual-scripting.md).

Reading takes nothing away in either case: the list stands for the whole step, whatever reads it,
so every component that polls sees the same events in the same order.

Every module also records the language standard (`__cplusplus`, or the Rust edition) and the
compiler it was built with; the engine refuses C++ modules older than C++20, and Rust modules
older than edition 2024 or built by a rustc older than 1.96.

## The header

`sdk/cpp/include/ackee/ackee_api.h` is generated from the Rust definitions in
`crates/ackee_script_api` by cbindgen, and a test fails if the checked-in header is out of date.
To add an engine function:

1. Append it to `AckeeApi` in `ackee_script_api` and bump the minor version.
2. Implement it in `ackee_script_host` and add it to the host table.
3. Regenerate the header with `ACKEE_BLESS=1 cargo test -p ackee_script_api --test header`.
4. Wrap it in both SDKs (`sdk/rust/ackee` and `sdk/cpp/include/ackee`) and the `ackee.cppm`
   module, and cover it in the SDK tests.

See [ADR 0001](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0001-c-abi-over-cxx.md),
[ADR 0004](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0004-script-object-model.md),
[ADR 0011](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0011-abi-extension-tables.md)
and [ADR 0012](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0012-reflection-v2.md).
