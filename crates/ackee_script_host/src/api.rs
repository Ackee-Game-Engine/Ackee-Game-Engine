//! The engine side of [`AckeeApi`]: functions modules call back into.

use std::ffi::{c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

use ackee_core::Time;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_platform::{Input, KeyCode};
use ackee_scene::Transform;
use ackee_script_api::*;

use crate::{
    ScriptEvent, ScriptHost, api_characters, api_gameplay, api_hierarchy, api_media, api_net,
    api_physics, api_ragdoll, api_reflect, api_terrain, api_weather,
};
use crate::{from_abi_entity, to_abi_entity};

pub(crate) static HOST_API: AckeeApi = AckeeApi {
    abi_major: ACKEE_API_VERSION_MAJOR,
    abi_minor: ACKEE_API_VERSION_MINOR,
    struct_size: size_of::<AckeeApi>() as u32,
    log: host_log,
    time_elapsed: host_time_elapsed,
    entity_is_alive: host_entity_is_alive,
    spawn: host_spawn,
    despawn: host_despawn,
    get_transform: host_get_transform,
    set_transform: host_set_transform,
    key_down: host_key_down,
    key_pressed: host_key_pressed,
    find_entity: api_gameplay::find_entity,
    entity_name: api_gameplay::entity_name,
    global_get: api_gameplay::global_get,
    global_set: api_gameplay::global_set,
    action_down: api_gameplay::action_down,
    action_pressed: api_gameplay::action_pressed,
    axis_value: api_gameplay::axis_value,
    velocity_get: api_gameplay::velocity_get,
    velocity_set: api_gameplay::velocity_set,
    apply_impulse: api_gameplay::apply_impulse,
    move_character: api_gameplay::move_character,
    raycast: api_gameplay::raycast,
    overlaps: api_gameplay::overlaps,
    play_sound: api_gameplay::play_sound,
    set_status_text: api_gameplay::set_status_text,
    spawn_prefab: api_gameplay::spawn_prefab,
    request_save: api_gameplay::request_save,
    request_load: api_gameplay::request_load,
    mouse_position: api_media::mouse_position,
    mouse_down: api_media::mouse_down,
    mouse_pressed: api_media::mouse_pressed,
    random: api_media::random,
    ui_screen_size: api_media::ui_screen_size,
    graphics_get: crate::api_graphics::graphics_get,
    graphics_set: crate::api_graphics::graphics_set,
    resolution_get: crate::api_graphics::resolution_get,
    resolution_set: crate::api_graphics::resolution_set,
    mouse_delta: crate::api_graphics::mouse_delta,
    mouse_capture: crate::api_graphics::mouse_capture,
    save_peek: crate::api_graphics::save_peek,
    quit: crate::api_graphics::quit,
    setting_get: crate::api_graphics::setting_get,
    setting_set: crate::api_graphics::setting_set,
    scene_reload: crate::api_graphics::scene_reload,
    ui_rect: api_media::ui_rect,
    ui_text: api_media::ui_text,
    ui_image: api_media::ui_image,
    particles_burst: api_media::particles_burst,
    particles_set_emitting: api_media::particles_set_emitting,
    animation_play: api_media::animation_play,
    animation_set_speed: api_media::animation_set_speed,
    animation_time: api_media::animation_time,
    sprite_play: api_media::sprite_play,
    sprite_set_frame: api_media::sprite_set_frame,
    sprite_set_color: api_media::sprite_set_color,
    sprite_set_flip: api_media::sprite_set_flip,
    profile_begin: api_media::profile_begin,
    profile_end: api_media::profile_end,
    fixed_tick: api_hierarchy::fixed_tick,
    fixed_step_seconds: api_hierarchy::fixed_step_seconds,
    get_local_transform: api_hierarchy::get_local_transform,
    set_local_transform: api_hierarchy::set_local_transform,
    get_parent: api_hierarchy::get_parent,
    set_parent: api_hierarchy::set_parent,
    child_count: api_hierarchy::child_count,
    child_at: api_hierarchy::child_at,
    string_assign: api_reflect::string_assign,
    string_release: api_reflect::string_release,
    array_resize: api_reflect::array_resize,
    array_release: api_reflect::array_release,
    call_function: api_reflect::call_function,
    event_emit: api_reflect::event_emit,
    component_get_field: api_reflect::component_get_field,
    component_set_field: api_reflect::component_set_field,
    physics_add_force: api_physics::physics_add_force,
    physics_add_force_at_point: api_physics::physics_add_force_at_point,
    physics_add_torque: api_physics::physics_add_torque,
    physics_apply_impulse_at_point: api_physics::physics_apply_impulse_at_point,
    physics_apply_torque_impulse: api_physics::physics_apply_torque_impulse,
    angular_velocity_get: api_physics::angular_velocity_get,
    angular_velocity_set: api_physics::angular_velocity_set,
    physics_layer_mask: api_physics::physics_layer_mask,
    raycast_layers: api_physics::raycast_layers,
    overlaps_layers: api_physics::overlaps_layers,
    shape_cast: api_physics::shape_cast,
    joint_get_position: api_physics::joint_get_position,
    joint_set_motor_target: api_physics::joint_set_motor_target,
    ragdoll_set_mode: api_ragdoll::ragdoll_set_mode,
    ragdoll_get_state: api_ragdoll::ragdoll_get_state,
    ragdoll_apply_impulse: api_ragdoll::ragdoll_apply_impulse,
    ragdoll_set_strength: api_ragdoll::ragdoll_set_strength,
    ragdoll_get_bone_transform: api_ragdoll::ragdoll_get_bone_transform,
    ragdoll_bone_index: api_ragdoll::ragdoll_bone_index,
    ragdoll_get_up: api_ragdoll::ragdoll_get_up,
    raycast_bone: api_ragdoll::raycast_bone,
    net_mode: api_net::net_mode,
    net_is_server: api_net::net_is_server,
    net_local_client: api_net::net_local_client,
    net_has_authority: api_net::net_has_authority,
    net_is_locally_controlled: api_net::net_is_locally_controlled,
    net_owner: api_net::net_owner,
    net_set_owner: api_net::net_set_owner,
    net_spawn: api_net::net_spawn,
    net_call_rpc: api_reflect::net_call_rpc,
    terrain_height_at: api_terrain::terrain_height_at,
    terrain_normal_at: api_terrain::terrain_normal_at,
    terrain_layer_at: api_terrain::terrain_layer_at,
    camera_set_focus_distance: api_gameplay::camera_set_focus_distance,
    camera_set_exposure_compensation: api_gameplay::camera_set_exposure_compensation,
    material_parameter_set: api_gameplay::material_parameter_set,
    material_parameter_get: api_gameplay::material_parameter_get,
    animation_set_parameter: api_characters::animation_set_parameter,
    animation_get_parameter: api_characters::animation_get_parameter,
    animation_play_graph: api_characters::animation_play_graph,
    animation_state: api_characters::animation_state,
    ik_set_target: api_characters::ik_set_target,
    ik_clear_target: api_characters::ik_clear_target,
    ik_set_target_socket: api_characters::ik_set_target_socket,
    look_at: api_characters::look_at,
    look_at_clear: api_characters::look_at_clear,
    foot_placement_set: api_characters::foot_placement_set,
    socket_transform: api_characters::socket_transform,
    morph_set_weight: api_characters::morph_set_weight,
    morph_get_weight: api_characters::morph_get_weight,
    face_set_weight: api_characters::face_set_weight,
    face_play_performance: api_characters::face_play_performance,
    face_stop: api_characters::face_stop,
    character_set_variant: api_characters::character_set_variant,
    animation_event_count: api_characters::animation_event_count,
    animation_event: api_characters::animation_event,
    wind_set: api_characters::wind_set,
    wind_get: api_characters::wind_get,
    weather_get: api_weather::weather_get,
    weather_set: api_weather::weather_set,
    weather_set_preset: api_weather::weather_set_preset,
    time_of_day_get: api_weather::time_of_day_get,
    time_of_day_set: api_weather::time_of_day_set,
    sun_direction: api_weather::sun_direction,
    weather_event_count: api_weather::weather_event_count,
    weather_event: api_weather::weather_event,
    sound_play_loop: api_weather::sound_play_loop,
    sound_set_volume: api_weather::sound_set_volume,
    sound_stop: api_weather::sound_stop,
    scene_load: crate::api_graphics::scene_load,
    pad_count: crate::api_input::pad_count,
    pad_connected: crate::api_input::pad_connected,
    pad_button_down: crate::api_input::pad_button_down,
    pad_button_pressed: crate::api_input::pad_button_pressed,
    pad_button_released: crate::api_input::pad_button_released,
    pad_axis: crate::api_input::pad_axis,
    pad_stick: crate::api_input::pad_stick,
    pad_family: crate::api_input::pad_family,
    pad_rumble: crate::api_input::pad_rumble,
    pad_set_deadzones: crate::api_input::pad_set_deadzones,
    last_input_device: crate::api_input::last_input_device,
    input_binding_name: crate::api_input::input_binding_name,
    mouse_wheel: crate::api_input::mouse_wheel,
    nav_agent: crate::api_nav::nav_agent,
    nav_find_path: crate::api_nav::nav_find_path,
    nav_nearest_point: crate::api_nav::nav_nearest_point,
    nav_random_point: crate::api_nav::nav_random_point,
    nav_raycast: crate::api_nav::nav_raycast,
    nav_height: crate::api_nav::nav_height,
    nav_area: crate::api_nav::nav_area,
    nav_set_area_cost: crate::api_nav::nav_set_area_cost,
    nav_set_link_enabled: crate::api_nav::nav_set_link_enabled,
    nav_rebuild: crate::api_nav::nav_rebuild,
    nav_version: crate::api_nav::nav_version,
    nav_path_stale: crate::api_nav::nav_path_stale,
    sound_set_reverb: crate::api_audio::sound_set_reverb,
    sound_clear_reverb: crate::api_audio::sound_clear_reverb,
    window_mode_get: crate::api_display::window_mode_get,
    window_mode_set: crate::api_display::window_mode_set,
    monitor_count: crate::api_display::monitor_count,
    monitor_get: crate::api_display::monitor_get,
    display_mode_count: crate::api_display::display_mode_count,
    display_mode_get: crate::api_display::display_mode_get,
    consent_get: crate::api_privacy::consent_get,
    consent_set: crate::api_privacy::consent_set,
    crash_reports_pending: crate::api_privacy::crash_reports_pending,
    sound_play_at: crate::api_audio::sound_play_at,
    sound_attach: crate::api_audio::sound_attach,
    ui_font: crate::api_media::ui_font,
    ui_text_box: crate::api_media::ui_text_box,
    ui_measure_text: crate::api_media::ui_measure_text,
    ui_set_clip: crate::api_media::ui_set_clip,
    input_text: crate::api_input::input_text,
    input_text_capture: crate::api_input::input_text_capture,
    input_key_label: crate::api_input::input_key_label,
    debug_line: crate::api_debug::debug_line,
    time_set_paused: crate::api_time::time_set_paused,
    time_set_scale: crate::api_time::time_set_scale,
    time_real_delta: crate::api_time::time_real_delta,
    time_paused: crate::api_time::time_paused,
    time_scale: crate::api_time::time_scale,
    asset_preload: crate::api_time::asset_preload,
    asset_state: crate::api_time::asset_state,
    foot_features_set: crate::api_characters::foot_features_set,
    foot_state: crate::api_characters::foot_state,
    event_bind: crate::bindings::event_bind,
    event_unbind: crate::bindings::event_unbind,
    component_has: crate::bindings::component_has,
    component_add: crate::bindings::component_add,
    component_remove: crate::bindings::component_remove,
    entities_with_component: crate::bindings::entities_with_component,
    audio_bus_volume_set: crate::api_audio::audio_bus_volume_set,
    audio_bus_volume_get: crate::api_audio::audio_bus_volume_get,
    overlap_sphere: crate::api_physics::overlap_sphere,
    overlap_box: crate::api_physics::overlap_box,
    overlap_capsule: crate::api_physics::overlap_capsule,
    character_resize: crate::api_gameplay::character_resize,
    audio_bus_find: crate::api_audio::audio_bus_find,
    audio_bus_filter_set: crate::api_audio::audio_bus_filter_set,
    audio_snapshot_blend: crate::api_audio::audio_snapshot_blend,
    sound_filter_set: crate::api_audio::sound_filter_set,
    sound_container_play: crate::api_audio::sound_container_play,
    sound_container_play_at: crate::api_audio::sound_container_play_at,
    music_play: crate::api_audio::music_play,
    music_stinger: crate::api_audio::music_stinger,
    music_intensity_set: crate::api_audio::music_intensity_set,
    music_stop: crate::api_audio::music_stop,
    sequence_play: crate::api_action::sequence_play,
    sequence_stop: crate::api_action::sequence_stop,
    sequence_time: crate::api_action::sequence_time,
    montage_play: crate::api_action::montage_play,
    montage_stop: crate::api_action::montage_stop,
    montage_jump: crate::api_action::montage_jump,
    montage_state: crate::api_action::montage_state,
    property_clip_play: crate::api_action::property_clip_play,
    property_clip_stop: crate::api_action::property_clip_stop,
    scene_add: crate::api_scenes::scene_add,
    scene_remove: crate::api_scenes::scene_remove,
    scene_added_state: crate::api_scenes::scene_added_state,
    scene_change: crate::api_scenes::scene_change,
    scene_change_progress: crate::api_scenes::scene_change_progress,
    achievement_unlock: crate::api_storefront::achievement_unlock,
    achievement_unlocked: crate::api_storefront::achievement_unlocked,
    stat_set: crate::api_storefront::stat_set,
    stat_get: crate::api_storefront::stat_get,
    leaderboard_submit: crate::api_storefront::leaderboard_submit,
    presence_set: crate::api_storefront::presence_set,
    overlay_active: crate::api_storefront::overlay_active,
    lobby_create: crate::api_storefront::lobby_create,
    lobby_join: crate::api_storefront::lobby_join,
    lobby_leave: crate::api_storefront::lobby_leave,
    lobby_invite: crate::api_storefront::lobby_invite,
    lobby_take_invite: crate::api_storefront::lobby_take_invite,
    net_host_relay: crate::api_storefront::net_host_relay,
    net_join_relay: crate::api_storefront::net_join_relay,
    test_fail: crate::api_storefront::test_fail,
    test_pass: crate::api_storefront::test_pass,
    blackboard_get_bool: crate::api_agents::blackboard_get_bool,
    blackboard_get_int: crate::api_agents::blackboard_get_int,
    blackboard_get_float: crate::api_agents::blackboard_get_float,
    blackboard_get_vector: crate::api_agents::blackboard_get_vector,
    blackboard_get_entity: crate::api_agents::blackboard_get_entity,
    blackboard_get_name: crate::api_agents::blackboard_get_name,
    blackboard_set_bool: crate::api_agents::blackboard_set_bool,
    blackboard_set_int: crate::api_agents::blackboard_set_int,
    blackboard_set_float: crate::api_agents::blackboard_set_float,
    blackboard_set_vector: crate::api_agents::blackboard_set_vector,
    blackboard_set_entity: crate::api_agents::blackboard_set_entity,
    blackboard_set_name: crate::api_agents::blackboard_set_name,
    blackboard_clear: crate::api_agents::blackboard_clear,
    blackboard_is_set: crate::api_agents::blackboard_is_set,
    behaviour_start: crate::api_agents::behaviour_start,
    behaviour_set_running: crate::api_agents::behaviour_set_running,
    behaviour_running: crate::api_agents::behaviour_running,
    behaviour_task: crate::api_agents::behaviour_task,
    behaviour_finish_task: crate::api_agents::behaviour_finish_task,
    perception_noise: crate::api_agents::perception_noise,
    perception_damage: crate::api_agents::perception_damage,
    perception_target: crate::api_agents::perception_target,
    perception_sense: crate::api_agents::perception_sense,
    perception_forget: crate::api_agents::perception_forget,
    env_query: crate::api_agents::env_query,
    vehicle_set_input: crate::api_vehicles::vehicle_set_input,
    vehicle_state: crate::api_vehicles::vehicle_state,
    vehicle_wheel: crate::api_vehicles::vehicle_wheel,
    sky_set: crate::api_sky::sky_set,
    sky_blend: crate::api_sky::sky_blend,
    sky_rotation: crate::api_sky::sky_rotation,
    sky_exposure: crate::api_sky::sky_exposure,
    terrain_biome_at: crate::api_terrain_gen::terrain_biome_at,
    terrain_scatter_near: crate::api_terrain_gen::terrain_scatter_near,
    water_height_at: crate::api_water::water_height_at,
    water_depth_at: crate::api_water::water_depth_at,
    water_flow_at: crate::api_water::water_flow_at,
    buoyancy_set: crate::api_water::buoyancy_set,
    in_water: crate::api_water::in_water,
    weather_at: crate::api_weather_map::weather_at,
    weather_storm_spawn: crate::api_weather_map::weather_storm_spawn,
    weather_storms: crate::api_weather_map::weather_storms,
    weather_forecast_set: crate::api_weather_map::weather_forecast_set,
    season_get: crate::api_weather_map::season_get,
    tag_add: crate::api_frameworks::tag_add,
    tag_remove: crate::api_frameworks::tag_remove,
    tag_has: crate::api_frameworks::tag_has,
    attribute_get: crate::api_frameworks::attribute_get,
    attribute_base: crate::api_frameworks::attribute_base,
    attribute_set_base: crate::api_frameworks::attribute_set_base,
    effect_apply: crate::api_frameworks::effect_apply,
    effect_remove: crate::api_frameworks::effect_remove,
    effect_settle: crate::api_frameworks::effect_settle,
    table_get: crate::api_frameworks::table_get,
    table_text: crate::api_frameworks::table_text,
    table_rows: crate::api_frameworks::table_rows,
    table_row_key: crate::api_frameworks::table_row_key,
    smart_object_find: crate::api_frameworks::smart_object_find,
    smart_object_claim: crate::api_frameworks::smart_object_claim,
    smart_object_release: crate::api_frameworks::smart_object_release,
    input_context_push: crate::api_frameworks::input_context_push,
    input_context_pop: crate::api_frameworks::input_context_pop,
    input_vector: crate::api_frameworks::input_vector,
    input_rebind: crate::api_frameworks::input_rebind,
    input_rebind_reset: crate::api_frameworks::input_rebind_reset,
    world_origin_get: crate::api_world_origin::world_origin_get,
    world_origin_rebase: crate::api_world_origin::world_origin_rebase,
    ui_rounded_rect: crate::api_ui::ui_rounded_rect,
    ui_border: crate::api_ui::ui_border,
    ui_linear_gradient: crate::api_ui::ui_linear_gradient,
    ui_radial_gradient: crate::api_ui::ui_radial_gradient,
    ui_nine_slice: crate::api_ui::ui_nine_slice,
    ui_quad: crate::api_ui::ui_quad,
    ui_rich_text: crate::api_ui::ui_rich_text,
    text_get: crate::api_ui::text_get,
    locale_get: crate::api_ui::locale_get,
    caption_show: crate::api_ui::caption_show,
    ui_world_target: crate::api_ui::ui_world_target,
    ui_world_hit: crate::api_ui::ui_world_hit,
    players_set_joining: crate::api_players::players_set_joining,
    player_count: crate::api_players::player_count,
    player_info: crate::api_players::player_info,
    player_remove: crate::api_players::player_remove,
    player_events: crate::api_players::player_events,
    player_action_down: crate::api_players::player_action_down,
    player_action_pressed: crate::api_players::player_action_pressed,
    player_axis: crate::api_players::player_axis,
    player_vector: crate::api_players::player_vector,
    player_context_push: crate::api_players::player_context_push,
    player_context_pop: crate::api_players::player_context_pop,
    player_rebind: crate::api_players::player_rebind,
    player_rumble: crate::api_players::player_rumble,
    pad_capabilities: crate::api_players::pad_capabilities,
    pad_motion: crate::api_players::pad_motion,
    pad_trigger_effect: crate::api_players::pad_trigger_effect,
    pad_haptic: crate::api_players::pad_haptic,
    steam_deck: crate::api_players::steam_deck,
    voice_set_mode: crate::api_connection::voice_set_mode,
    voice_set_push_to_talk: crate::api_connection::voice_set_push_to_talk,
    voice_set_muted: crate::api_connection::voice_set_muted,
    voice_mute_player: crate::api_connection::voice_mute_player,
    voice_set_volume: crate::api_connection::voice_set_volume,
    voice_set_range: crate::api_connection::voice_set_range,
    voice_talking: crate::api_connection::voice_talking,
    voice_sending: crate::api_connection::voice_sending,
    net_connection_events: crate::api_connection::net_connection_events,
    net_reconnecting: crate::api_connection::net_reconnecting,
    destruction_damage_at: crate::api_destruction::destruction_damage_at,
    destructible_damage: crate::api_destruction::destructible_damage,
    destructible_shatter: crate::api_destruction::destructible_shatter,
    destructible_state: crate::api_destruction::destructible_state,
    destructible_hash: crate::api_destruction::destructible_hash,
    soft_body_impulse: crate::api_destruction::soft_body_impulse,
    soft_body_volume: crate::api_destruction::soft_body_volume,
    soft_body_set_compliance: crate::api_destruction::soft_body_set_compliance,
    vat_member_count: crate::api_render_extras::vat_member_count,
    vat_member: crate::api_render_extras::vat_member,
    vat_set_member: crate::api_render_extras::vat_set_member,
    vat_add_member: crate::api_render_extras::vat_add_member,
    vat_play: crate::api_render_extras::vat_play,
    post_effect_set: crate::api_render_extras::post_effect_set,
    post_effect_get: crate::api_render_extras::post_effect_get,
    post_effect_enable: crate::api_render_extras::post_effect_enable,
    synth_play: crate::api_synth::synth_play,
    synth_play_at: crate::api_synth::synth_play_at,
    synth_set: crate::api_synth::synth_set,
    synth_get: crate::api_synth::synth_get,
    synth_trigger: crate::api_synth::synth_trigger,
    synth_set_position: crate::api_synth::synth_set_position,
    synth_stop: crate::api_synth::synth_stop,
    synth_playing: crate::api_synth::synth_playing,
    fbik_set_effector: crate::api_full_body::fbik_set_effector,
    fbik_pin_effector: crate::api_full_body::fbik_pin_effector,
    fbik_clear_effector: crate::api_full_body::fbik_clear_effector,
    fbik_set_joint: crate::api_full_body::fbik_set_joint,
    fbik_set_body: crate::api_full_body::fbik_set_body,
    fbik_effector_error: crate::api_full_body::fbik_effector_error,
    component_require: crate::api_reactivity::component_require,
    observer_add: crate::api_reactivity::observer_add,
    observer_remove: crate::api_reactivity::observer_remove,
    event_trigger: crate::api_reactivity::event_trigger,
    crowd_agent_count: crate::api_crowd_agents::crowd_agent_count,
    crowd_arrived_count: crate::api_crowd_agents::crowd_arrived_count,
    crowd_agent_add: crate::api_crowd_agents::crowd_agent_add,
    crowd_agent_remove: crate::api_crowd_agents::crowd_agent_remove,
    crowd_agent_set_goal: crate::api_crowd_agents::crowd_agent_set_goal,
    crowd_agent: crate::api_crowd_agents::crowd_agent,
    net_set_host_migration: crate::api_net::net_set_host_migration,
    net_host_migration: crate::api_net::net_host_migration,
    platform_services_reason: crate::api_storefront::platform_services_reason,
    save_delete: crate::api_storefront::save_delete,
    sky_image_weight: crate::api_sky::sky_image_weight,
    sky_night_set: crate::api_sky::sky_night_set,
    audio_bus_eq_set: crate::api_audio::audio_bus_eq_set,
    sound_eq_set: crate::api_audio::sound_eq_set,
    weather_lens_drops_set: crate::api_weather::weather_lens_drops_set,
    weather_lens_drops_get: crate::api_weather::weather_lens_drops_get,
    input_bindings_get: crate::api_frameworks::input_bindings_get,
    input_bindings_set: crate::api_frameworks::input_bindings_set,
    ui_accessible: crate::api_ui::ui_accessible,
    ui_world_canvas_depth_test: crate::api_ui::ui_world_canvas_depth_test,
    crowd_bands_set: crate::api_render_extras::crowd_bands_set,
    crowd_bands_get: crate::api_render_extras::crowd_bands_get,
    impostor_set: crate::api_render_extras::impostor_set,
    impostor_clear: crate::api_render_extras::impostor_clear,
    particle_count: crate::api_render_extras::particle_count,
    particle_state_hash: crate::api_render_extras::particle_state_hash,
    dlc_owned: crate::api_storefront::dlc_owned,
    store_open: crate::api_storefront::store_open,
    dlc_take_installed: crate::api_storefront::dlc_take_installed,
    body2d_velocity: crate::api_two_d::body2d_velocity,
    body2d_set_velocity: crate::api_two_d::body2d_set_velocity,
    body2d_impulse: crate::api_two_d::body2d_impulse,
    raycast_2d: crate::api_two_d::raycast_2d,
    character2d_move: crate::api_two_d::character2d_move,
    tile_get: crate::api_two_d::tile_get,
    tile_set: crate::api_two_d::tile_set,
    tile_paint_terrain: crate::api_two_d::tile_paint_terrain,
    skeleton2d_play: crate::api_two_d::skeleton2d_play,
    light2d_set: crate::api_two_d::light2d_set,
};

/// What a callback asked of the host that waits until it returns (ABI 1.25).
#[derive(Debug, Clone)]
pub(crate) enum HostRequest {
    Bind(crate::EventBinding),
    Unbind(crate::EventBinding),
    Add(Entity, String),
    Remove(Entity, String),
}

/// State behind the opaque `host` pointer during script callbacks.
pub(crate) struct HostState {
    /// Valid only while a callback runs (set by [`HostState::call_object`]).
    world: *mut World,
    elapsed: f64,
    despawns: Vec<Entity>,
    /// The host running the callbacks, for type lookups. Only read while callbacks run.
    pub(crate) script_host: *const ScriptHost,
    /// Objects whose callback or function is running; they can't be called or have their
    /// fields accessed through the engine meanwhile.
    pub(crate) active_objects: Vec<*mut u8>,
    /// The entities those objects belong to, innermost last.
    active_entities: Vec<Entity>,
    /// Events emitted during the callbacks, delivered afterwards.
    pub(crate) events: Vec<ScriptEvent>,
    /// Bindings and components added or removed during the callbacks, applied afterwards.
    pub(crate) requests: Vec<HostRequest>,
    /// Text read from engine components, kept alive until the callbacks finish.
    pub(crate) engine_text: Vec<String>,
    /// Set while this state belongs to a worker running a chunk of a parallel type's ticks.
    ///
    /// The engine API is then **refused by default**: only the calls explicitly marked
    /// parallel-safe go through, and everything else returns its default and is recorded in
    /// `refused`. Refusing by default is the only safe way round: a call nobody has audited
    /// could reach another entity's component, and a data race is a worse outcome than a
    /// feature that does not work in a parallel tick.
    pub(crate) parallel: bool,
    /// Type names whose callback reached for something the parallel subset does not allow.
    /// The host logs each one once, after the chunks are merged.
    pub(crate) refused: Vec<String>,
    /// The type whose callback is running, for that message.
    pub(crate) current_type: Option<String>,
    /// Where `ui_*` draws go (ABI 1.40): the calling entity and the world canvas it chose;
    /// the screen for any other caller.
    pub(crate) ui_target: Option<(Entity, Entity)>,
}

impl HostState {
    pub(crate) fn new(host: &ScriptHost) -> Self {
        Self {
            world: std::ptr::null_mut(),
            elapsed: host.elapsed,
            despawns: Vec::new(),
            script_host: host,
            active_objects: Vec::new(),
            active_entities: Vec::new(),
            events: Vec::new(),
            requests: Vec::new(),
            engine_text: Vec::new(),
            parallel: false,
            refused: Vec::new(),
            current_type: None,
            ui_target: None,
        }
    }

    /// A state for one worker running a chunk of a parallel type's entities.
    ///
    /// # Safety
    /// `world` must stay valid for the chunk, and every other worker's callbacks must touch
    /// only their own entities — which is what the parallel subset enforces.
    pub(crate) unsafe fn for_chunk(host: &ScriptHost, world: *mut World, type_name: &str) -> Self {
        let mut state = Self::new(host);
        state.world = world;
        state.parallel = true;
        state.current_type = Some(type_name.to_owned());
        state
    }

    /// Records that a callback reached outside the parallel subset.
    pub(crate) fn refuse(&mut self) {
        if let Some(name) = &self.current_type
            && !self.refused.contains(name)
        {
            self.refused.push(name.clone());
        }
    }

    /// Runs a module callback on `object` with a context for `entity`.
    pub(crate) fn call_object(
        &mut self,
        world: &mut World,
        entity: Entity,
        object: *mut u8,
        callback: impl FnOnce(*const AckeeContext) -> AckeeStatus,
    ) -> AckeeStatus {
        let previous = std::mem::replace(&mut self.world, world);
        self.active_objects.push(object);
        self.active_entities.push(entity);
        let context = AckeeContext {
            api: &HOST_API,
            host: (self as *mut Self).cast::<c_void>(),
            entity: to_abi_entity(entity),
        };
        let status = callback(&context);
        self.active_objects.pop();
        self.active_entities.pop();
        self.world = previous;
        status
    }

    /// [`HostState::call_object`] for a worker whose world pointer is already set.
    pub(crate) fn call_object_raw(
        &mut self,
        entity: Entity,
        object: *mut u8,
        callback: impl FnOnce(*const AckeeContext) -> AckeeStatus,
    ) -> AckeeStatus {
        self.active_objects.push(object);
        self.active_entities.push(entity);
        let context = AckeeContext {
            api: &HOST_API,
            host: (self as *mut Self).cast::<c_void>(),
            entity: to_abi_entity(entity),
        };
        let status = callback(&context);
        self.active_objects.pop();
        self.active_entities.pop();
        status
    }

    /// What this worker queued, for the caller to merge.
    pub(crate) fn into_queues(mut self) -> (Vec<Entity>, Vec<ScriptEvent>, Vec<String>) {
        (
            std::mem::take(&mut self.despawns),
            std::mem::take(&mut self.events),
            std::mem::take(&mut self.refused),
        )
    }

    /// Merges one worker's queues, keeping the order the chunks were produced in.
    pub(crate) fn merge_from_chunk(
        &mut self,
        despawns: Vec<Entity>,
        events: Vec<ScriptEvent>,
        refused: Vec<String>,
    ) {
        for entity in despawns {
            if !self.despawns.contains(&entity) {
                self.despawns.push(entity);
            }
        }
        self.events.extend(events);
        for name in refused {
            if !self.refused.contains(&name) {
                self.refused.push(name);
            }
        }
    }

    /// The entity whose callback is running.
    pub(crate) fn current_entity(&self) -> Option<Entity> {
        self.active_entities.last().copied()
    }

    pub(crate) fn take_refusals(&mut self) -> Vec<String> {
        std::mem::take(&mut self.refused)
    }

    pub(crate) fn take_despawns(&mut self) -> Vec<Entity> {
        std::mem::take(&mut self.despawns)
    }
}

/// Runs `f` with the host state and world, catching panics (which must not unwind into C).
///
/// **Refused inside a parallel tick.** Most of the engine API can reach any entity, and a
/// parallel tick may only touch its own, so anything that has not been audited and marked
/// [`with_host_parallel_safe`] returns its default there. See [`HostState::parallel`].
pub(crate) fn with_host<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    with_host_inner(host, default, false, f)
}

/// [`with_host`] for a call that is safe inside a parallel tick: it reads shared state, or it
/// touches only the callback's own entity, or it queues a request in this worker's own state.
pub(crate) fn with_host_parallel_safe<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    with_host_inner(host, default, true, f)
}

/// [`with_host_parallel_safe`] for a call that names an entity: allowed in a parallel tick
/// only when that entity is the one whose callback is running.
pub(crate) fn with_host_own_entity<T: Clone>(
    host: *mut c_void,
    entity: Entity,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    let fallback = default.clone();
    with_host_inner(host, default, true, move |state, world| {
        if state.parallel && state.current_entity() != Some(entity) {
            state.refuse();
            return fallback;
        }
        f(state, world)
    })
}

fn with_host_inner<T>(
    host: *mut c_void,
    default: T,
    parallel_safe: bool,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    if host.is_null() {
        return default;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: modules only receive `host` pointers from `HostState::call`, which keeps
        // the state and its world pointer valid for the duration of the callback.
        let state = unsafe { &mut *host.cast::<HostState>() };
        if state.world.is_null() {
            return None;
        }
        if state.parallel && !parallel_safe {
            state.refuse();
            return None;
        }
        // SAFETY: as above. In a parallel tick the callbacks that reach here touch only their
        // own entity or read shared state, so the workers' worlds do not overlap.
        let world = unsafe { &mut *state.world };
        Some(f(state, world))
    }))
    .ok()
    .flatten()
    .unwrap_or(default)
}

unsafe extern "C" fn host_log(
    _host: *mut c_void,
    level: u32,
    message: *const c_char,
    length: usize,
) {
    let _ = catch_unwind(|| {
        let text = if message.is_null() {
            String::new()
        } else {
            // SAFETY: the module guarantees `message` is valid for `length` bytes.
            let bytes = unsafe { std::slice::from_raw_parts(message.cast::<u8>(), length) };
            String::from_utf8_lossy(bytes).into_owned()
        };
        match level {
            ACKEE_LOG_TRACE => ackee_core::log::trace!(target: "script", "{text}"),
            ACKEE_LOG_DEBUG => ackee_core::log::debug!(target: "script", "{text}"),
            ACKEE_LOG_INFO => ackee_core::log::info!(target: "script", "{text}"),
            ACKEE_LOG_WARN => ackee_core::log::warn!(target: "script", "{text}"),
            _ => ackee_core::log::error!(target: "script", "{text}"),
        }
    });
}

unsafe extern "C" fn host_time_elapsed(host: *mut c_void) -> f64 {
    with_host_parallel_safe(host, 0.0, |state, world| {
        world
            .resource::<Time>()
            .map_or(state.elapsed, |t| f64::from(t.elapsed_secs()))
    })
}

unsafe extern "C" fn host_entity_is_alive(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_host_parallel_safe(host, false, |_, world| {
        world.is_alive(from_abi_entity(entity))
    })
}

unsafe extern "C" fn host_spawn(host: *mut c_void) -> AckeeEntity {
    with_host(host, AckeeEntity::default(), |_, world| {
        to_abi_entity(world.spawn())
    })
}

unsafe extern "C" fn host_despawn(host: *mut c_void, entity: AckeeEntity) -> AckeeStatus {
    // The despawn is queued in this worker's own state and merged in entity order afterwards.
    with_host_parallel_safe(host, ACKEE_ERROR, |state, world| {
        let entity = from_abi_entity(entity);
        if !world.is_alive(entity) {
            return ACKEE_ERROR;
        }
        if !state.despawns.contains(&entity) {
            state.despawns.push(entity);
        }
        ACKEE_OK
    })
}

unsafe extern "C" fn host_get_transform(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeTransform,
) -> AckeeStatus {
    if out.is_null() {
        return ACKEE_ERROR;
    }
    with_host_own_entity(
        host,
        from_abi_entity(entity),
        ACKEE_ERROR,
        |state, world| {
            let entity = from_abi_entity(entity);
            // Composing a world transform walks the parents, and another worker may be writing
            // one of them. A parallel tick may read its own transform only when it is a root.
            if state.parallel && world.has::<ackee_scene::Parent>(entity) {
                state.refuse();
                return ACKEE_ERROR;
            }
            match ackee_scene::hierarchy::world_transform(world, entity) {
                Some(t) => {
                    // SAFETY: `out` is non-null and the module guarantees it is writable.
                    unsafe { out.write(to_abi_transform(&t)) };
                    ACKEE_OK
                }
                None => ACKEE_ERROR,
            }
        },
    )
}

unsafe extern "C" fn host_set_transform(
    host: *mut c_void,
    entity: AckeeEntity,
    value: *const AckeeTransform,
) -> AckeeStatus {
    if value.is_null() {
        return ACKEE_ERROR;
    }
    // SAFETY: `value` is non-null and the module guarantees it is readable.
    let value = unsafe { value.read() };
    with_host_own_entity(
        host,
        from_abi_entity(entity),
        ACKEE_ERROR,
        |state, world| {
            let entity = from_abi_entity(entity);
            let transform = from_abi_transform(&value);
            // In a parallel tick: only its own transform, only if it is a root (a parented write
            // goes up the hierarchy) and only if there is one already (adding a component moves
            // the entity between archetypes, which no worker may do).
            if state.parallel
                && (world.has::<ackee_scene::Parent>(entity) || !world.has::<Transform>(entity))
            {
                state.refuse();
                return ACKEE_ERROR;
            }
            if world.has::<ackee_scene::Parent>(entity) {
                ackee_scene::hierarchy::set_world_transform(world, entity, transform);
                return ACKEE_OK;
            }
            if let Some(existing) = world.get_mut::<Transform>(entity) {
                *existing = transform;
                return ACKEE_OK;
            }
            match world.insert(entity, transform) {
                Ok(()) => ACKEE_OK,
                Err(_) => ACKEE_ERROR,
            }
        },
    )
}

unsafe extern "C" fn host_key_down(host: *mut c_void, key: u32) -> bool {
    with_host(host, false, |_, world| {
        key_code(key).is_some_and(|k| {
            world
                .resource::<Input>()
                .is_some_and(|input| input.key_down(k))
        })
    })
}

unsafe extern "C" fn host_key_pressed(host: *mut c_void, key: u32) -> bool {
    with_host(host, false, |_, world| {
        key_code(key).is_some_and(|k| {
            world
                .resource::<Input>()
                .is_some_and(|input| input.key_pressed(k))
        })
    })
}

pub(crate) fn to_abi_transform(t: &Transform) -> AckeeTransform {
    AckeeTransform {
        translation: AckeeVec3 {
            x: t.translation.x,
            y: t.translation.y,
            z: t.translation.z,
        },
        rotation: AckeeQuat {
            x: t.rotation.x,
            y: t.rotation.y,
            z: t.rotation.z,
            w: t.rotation.w,
        },
        scale: AckeeVec3 {
            x: t.scale.x,
            y: t.scale.y,
            z: t.scale.z,
        },
    }
}

pub(crate) fn from_abi_transform(t: &AckeeTransform) -> Transform {
    Transform {
        translation: Vec3::new(t.translation.x, t.translation.y, t.translation.z),
        rotation: Quat::from_xyzw(t.rotation.x, t.rotation.y, t.rotation.z, t.rotation.w),
        scale: Vec3::new(t.scale.x, t.scale.y, t.scale.z),
    }
}

/// The ABI's code for a key (ABI 1.49's bindings): `ACKEE_KEY_UNKNOWN` for one it has none for.
pub(crate) fn abi_key(key: KeyCode) -> u32 {
    (ACKEE_KEY_A..=ACKEE_KEY_F1)
        .find(|&code| key_code(code) == Some(key))
        .unwrap_or(ACKEE_KEY_UNKNOWN)
}

pub(crate) fn key_code(key: u32) -> Option<KeyCode> {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [KeyCode; 10] = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    Some(match key {
        ACKEE_KEY_A..=ACKEE_KEY_Z => LETTERS[(key - ACKEE_KEY_A) as usize],
        ACKEE_KEY_DIGIT_0..=ACKEE_KEY_DIGIT_9 => DIGITS[(key - ACKEE_KEY_DIGIT_0) as usize],
        ACKEE_KEY_SPACE => Space,
        ACKEE_KEY_ENTER => Enter,
        ACKEE_KEY_ESCAPE => Escape,
        ACKEE_KEY_TAB => Tab,
        ACKEE_KEY_BACKSPACE => Backspace,
        ACKEE_KEY_LEFT => ArrowLeft,
        ACKEE_KEY_RIGHT => ArrowRight,
        ACKEE_KEY_UP => ArrowUp,
        ACKEE_KEY_DOWN => ArrowDown,
        ACKEE_KEY_SHIFT_LEFT => ShiftLeft,
        ACKEE_KEY_SHIFT_RIGHT => ShiftRight,
        ACKEE_KEY_CONTROL_LEFT => ControlLeft,
        ACKEE_KEY_CONTROL_RIGHT => ControlRight,
        ACKEE_KEY_ALT_LEFT => AltLeft,
        ACKEE_KEY_ALT_RIGHT => AltRight,
        ACKEE_KEY_BACKQUOTE => Backquote,
        ACKEE_KEY_MINUS => Minus,
        ACKEE_KEY_EQUAL => Equal,
        ACKEE_KEY_PERIOD => Period,
        ACKEE_KEY_F1 => F1,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_mapping_covers_ranges() {
        assert_eq!(key_code(ACKEE_KEY_A), Some(KeyCode::KeyA));
        assert_eq!(key_code(ACKEE_KEY_Z), Some(KeyCode::KeyZ));
        assert_eq!(key_code(ACKEE_KEY_DIGIT_7), Some(KeyCode::Digit7));
        assert_eq!(key_code(ACKEE_KEY_ALT_RIGHT), Some(KeyCode::AltRight));
        assert_eq!(key_code(ACKEE_KEY_BACKQUOTE), Some(KeyCode::Backquote));
        assert_eq!(key_code(ACKEE_KEY_MINUS), Some(KeyCode::Minus));
        assert_eq!(key_code(ACKEE_KEY_EQUAL), Some(KeyCode::Equal));
        assert_eq!(key_code(ACKEE_KEY_PERIOD), Some(KeyCode::Period));
        assert_eq!(key_code(ACKEE_KEY_F1), Some(KeyCode::F1));
        assert_eq!(key_code(ACKEE_KEY_F1 + 1), None);
        assert_eq!(key_code(ACKEE_KEY_UNKNOWN), None);
        assert_eq!(key_code(999), None);
    }

    #[test]
    fn transform_round_trips_through_abi() {
        let t = Transform::from_xyz(1.0, 2.0, 3.0)
            .looking_at(Vec3::ZERO, Vec3::Y)
            .with_scale(Vec3::splat(2.0));
        assert_eq!(from_abi_transform(&to_abi_transform(&t)), t);
    }

    #[test]
    fn api_functions_are_safe_with_null_host() {
        // SAFETY: null host pointers are explicitly handled.
        unsafe {
            assert!(!(HOST_API.entity_is_alive)(
                std::ptr::null_mut(),
                AckeeEntity::default()
            ));
            assert_eq!(
                (HOST_API.despawn)(std::ptr::null_mut(), AckeeEntity::default()),
                ACKEE_ERROR
            );
            (HOST_API.log)(std::ptr::null_mut(), ACKEE_LOG_INFO, c"hi".as_ptr(), 2);
        }
    }

    /// The calls ABI 1.10 added, which take pointers of their own on top of the host's.
    #[test]
    fn the_phase_19_calls_are_safe_with_null_pointers() {
        let mut value = [0.0f32; 4];
        // SAFETY: every one of these is a null the call is documented to reject.
        unsafe {
            assert_eq!(
                (HOST_API.camera_set_focus_distance)(
                    std::ptr::null_mut(),
                    AckeeEntity::default(),
                    4.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.camera_set_exposure_compensation)(
                    std::ptr::null_mut(),
                    AckeeEntity::default(),
                    1.0
                ),
                ACKEE_ERROR
            );
            // A null host, then a valid-looking name with a null value: the second is the one
            // that would read four floats out of nothing.
            assert_eq!(
                (HOST_API.material_parameter_set)(
                    std::ptr::null_mut(),
                    c"wetness".as_ptr(),
                    7,
                    [1.0f32; 4].as_ptr()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.material_parameter_set)(
                    std::ptr::null_mut(),
                    c"wetness".as_ptr(),
                    7,
                    std::ptr::null()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.material_parameter_get)(
                    std::ptr::null_mut(),
                    c"wetness".as_ptr(),
                    7,
                    value.as_mut_ptr()
                ),
                ACKEE_ERROR
            );
            assert_eq!(value, [0.0; 4], "and it wrote nothing");
        }
    }

    /// The character calls ABI 1.14 added. Each one takes a name, and several take vectors or an
    /// output of their own: a null in any of those positions is refused rather than read.
    #[test]
    fn the_character_calls_are_safe_with_null_pointers() {
        let null = std::ptr::null_mut();
        let entity = AckeeEntity::default();
        let mut position = AckeeVec3::default();
        let mut value = AckeeValue {
            type_: ACKEE_PROPERTY_F32,
            _reserved: 0,
            data: AckeeValueData { f32_: 3.0 },
        };
        // SAFETY: every one of these is a null the call is documented to reject, and the
        // non-null pointers are valid for the call.
        unsafe {
            // A null host: the value pointer is valid, so what is checked is the host.
            assert_eq!(
                (HOST_API.animation_set_parameter)(null, entity, c"speed".as_ptr(), 5, &value),
                ACKEE_ERROR
            );
            // A live-looking name with no value: this is the one that would read a union out of
            // nothing.
            assert_eq!(
                (HOST_API.animation_set_parameter)(
                    null,
                    entity,
                    c"speed".as_ptr(),
                    5,
                    std::ptr::null()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.animation_get_parameter)(
                    null,
                    entity,
                    c"speed".as_ptr(),
                    5,
                    std::ptr::null_mut()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.animation_get_parameter)(null, entity, c"speed".as_ptr(), 5, &mut value),
                ACKEE_ERROR
            );
            assert_eq!(value.data.f32_, 3.0, "and it wrote nothing");
            assert_eq!(
                (HOST_API.animation_play_graph)(null, entity, c"a.animgraph.ron".as_ptr(), 15),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.animation_state)(
                    null,
                    entity,
                    c"Locomotion".as_ptr(),
                    10,
                    std::ptr::null_mut(),
                    0
                ),
                0
            );
            assert_eq!(
                (HOST_API.ik_set_target)(
                    null,
                    entity,
                    c"LeftHand".as_ptr(),
                    8,
                    std::ptr::null(),
                    std::ptr::null(),
                    1.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.ik_set_target)(
                    null,
                    entity,
                    c"LeftHand".as_ptr(),
                    8,
                    &position,
                    std::ptr::null(),
                    1.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.ik_clear_target)(null, entity, c"LeftHand".as_ptr(), 8),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.ik_set_target_socket)(
                    null,
                    entity,
                    c"LeftHand".as_ptr(),
                    8,
                    entity,
                    c"Grip".as_ptr(),
                    4,
                    1.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.look_at)(null, entity, c"Head".as_ptr(), 4, std::ptr::null(), 1.0),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.look_at_clear)(null, entity, c"Head".as_ptr(), 4),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.foot_placement_set)(null, entity, true),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.socket_transform)(
                    null,
                    entity,
                    c"Grip".as_ptr(),
                    4,
                    &mut position,
                    std::ptr::null_mut()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (position.x, position.y, position.z),
                (0.0, 0.0, 0.0),
                "and it wrote nothing"
            );
            assert_eq!(
                (HOST_API.morph_set_weight)(null, entity, c"jawOpen".as_ptr(), 7, 0.5),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.morph_get_weight)(null, entity, c"jawOpen".as_ptr(), 7),
                0.0
            );
            assert_eq!(
                (HOST_API.face_set_weight)(null, entity, c"jawOpen".as_ptr(), 7, 0.5),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.face_play_performance)(null, entity, c"a.facecap.ron".as_ptr(), 13, true),
                ACKEE_ERROR
            );
            assert_eq!((HOST_API.face_stop)(null, entity), ACKEE_ERROR);
            assert_eq!(
                (HOST_API.character_set_variant)(null, entity, c"Winter".as_ptr(), 6),
                ACKEE_ERROR
            );
            assert_eq!((HOST_API.animation_event_count)(null, entity), 0);
            let (mut clip_length, mut name_length) = (7usize, 7usize);
            assert_eq!(
                (HOST_API.animation_event)(
                    null,
                    entity,
                    0,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    0,
                    &mut clip_length,
                    &mut name_length
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (clip_length, name_length),
                (7, 7),
                "an event nobody fired sets no length"
            );
            // A name that is not UTF-8 is refused wherever one is taken, whatever the host.
            let bad = [0xffu8, 0xfe];
            assert_eq!(
                (HOST_API.animation_play_graph)(null, entity, bad.as_ptr().cast(), bad.len()),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.morph_get_weight)(null, entity, bad.as_ptr().cast(), bad.len()),
                0.0
            );
        }
    }
}
