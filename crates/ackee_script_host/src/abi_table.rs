//! The scripting ABI's host side as one table (Phase 68f, ADR 0123).
//!
//! Each row is one call of [`AckeeApi`]: its C name, its parameters by kind, the value it
//! returns when an argument is refused or the host is missing, how it reaches the host, and the
//! safe engine function it calls. [`ackee_abi_core::abi_table!`] generates the `extern "C"`
//! shim, [`HOST_API`] and [`ABI_CALLS`] from the rows; every pointer check, length check, UTF-8
//! decode, out-buffer copy and panic guard is in `ackee_abi_core`, once. A new call is a row
//! and a safe function, and no new `unsafe` block.
//!
//! The rows keep the order the hand-written table had (the graph coverage and the book's node
//! reference list calls in it). A `manual` row names a hand-written shim, for the calls whose
//! work is itself about raw memory (the ABI's strings, arrays and reflected values).
//!
//! The modes:
//! - `host`: [`with_host`](crate::api::with_host): refused in a parallel tick;
//! - `parallel`: [`with_host_parallel_safe`](crate::api::with_host_parallel_safe);
//! - `own(entity)`: [`with_host_own_entity`](crate::api::with_host_own_entity), allowed in a
//!   parallel tick for the callback's own entity;
//! - `free`: no host at all.
//!
//! An engine function for the first three takes `(&mut HostState, &mut World, arguments...)`.

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::HostState;

/// How a row reaches the host: the functions its `mode` names.
mod modes {
    use super::*;

    pub(super) fn host<T>(
        host: *mut c_void,
        default: T,
        f: impl FnOnce(&mut HostState, &mut World) -> T,
    ) -> T {
        crate::api::with_host(host, default, f)
    }

    pub(super) fn parallel<T>(
        host: *mut c_void,
        default: T,
        f: impl FnOnce(&mut HostState, &mut World) -> T,
    ) -> T {
        crate::api::with_host_parallel_safe(host, default, f)
    }

    pub(super) fn own<T: Clone>(
        host: *mut c_void,
        entity: AckeeEntity,
        default: T,
        f: impl FnOnce(&mut HostState, &mut World) -> T,
    ) -> T {
        crate::api::with_host_own_entity(host, crate::from_abi_entity(entity), default, f)
    }
}

ackee_abi_core::abi_table! {
    /// The function table every module is given.
    pub(crate) static HOST_API: AckeeApi {
        abi_major: ACKEE_API_VERSION_MAJOR,
        abi_minor: ACKEE_API_VERSION_MINOR,
        struct_size: size_of::<AckeeApi>() as u32,
    }
    modes: modes;

    log(level: u32, message: LossyStr); free => crate::api::log;
    time_elapsed() -> f64 = 0.0; parallel => crate::api::time_elapsed;
    entity_is_alive(entity: AckeeEntity) -> bool = false; parallel => crate::api::entity_is_alive;
    spawn() -> AckeeEntity = AckeeEntity::default(); host => crate::api::spawn;
    despawn(entity: AckeeEntity) -> AckeeStatus = ACKEE_ERROR; parallel => crate::api::despawn;
    get_transform(entity: AckeeEntity, out: Out<AckeeTransform>) -> AckeeStatus = ACKEE_ERROR;
        own(entity) => crate::api::get_transform;
    set_transform(entity: AckeeEntity, value: In<AckeeTransform>) -> AckeeStatus = ACKEE_ERROR;
        own(entity) => crate::api::set_transform;
    key_down(key: u32) -> bool = false; host => crate::api::key_down;
    key_pressed(key: u32) -> bool = false; host => crate::api::key_pressed;
    find_entity(name: Str) -> AckeeEntity = AckeeEntity::default(); host =>
        crate::api_gameplay::find_entity;
    entity_name(entity: AckeeEntity, out: TextOut) -> usize = 0; host =>
        crate::api_gameplay::entity_name;
    global_get(name: Str) -> f64 = 0.0; host => crate::api_gameplay::global_get;
    global_set(name: Str, value: f64); host => crate::api_gameplay::global_set;
    action_down(name: Str) -> bool = false; host => crate::api_gameplay::action_down;
    action_pressed(name: Str) -> bool = false; host => crate::api_gameplay::action_pressed;
    axis_value(name: Str) -> f32 = 0.0; host => crate::api_gameplay::axis_value;
    velocity_get(entity: AckeeEntity, out: Out<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_gameplay::velocity_get;
    velocity_set(entity: AckeeEntity, value: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_gameplay::velocity_set;
    apply_impulse(entity: AckeeEntity, impulse: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_gameplay::apply_impulse;
    move_character(entity: AckeeEntity, desired: In<AckeeVec3>, delta_seconds: f32, out: OptOut<AckeeCharacterMove>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_gameplay::move_character;
    raycast(origin: In<AckeeVec3>, direction: In<AckeeVec3>, max_distance: f32, exclude: AckeeEntity, out: OptOut<AckeeRayHit>) -> bool = false;
        host => crate::api_gameplay::raycast;
    overlaps(entity: AckeeEntity, out: SliceOut<AckeeEntity, u32>) -> u32 = 0; host =>
        crate::api_gameplay::overlaps;
    play_sound(path: Str, volume: f32) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_gameplay::play_sound;
    set_status_text(value: Str); host => crate::api_gameplay::set_status_text;
    spawn_prefab(path: Str, transform: OptIn<AckeeTransform>) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_gameplay::spawn_prefab;
    request_save(slot: Str) -> AckeeStatus = ACKEE_ERROR; host => crate::api_gameplay::request_save;
    request_load(slot: Str) -> AckeeStatus = ACKEE_ERROR; host => crate::api_gameplay::request_load;
    mouse_position(out: OptOut<AckeeVec2>) -> bool = false;
        host => crate::api_media::mouse_position;
    mouse_down(raw: u32) -> bool = false; host => crate::api_media::mouse_down;
    mouse_pressed(raw: u32) -> bool = false; host => crate::api_media::mouse_pressed;
    random() -> f64 = 0.0; host => crate::api_media::random;
    ui_screen_size(out: OptOut<AckeeVec2>); host => crate::api_media::ui_screen_size;
    graphics_get(name: Str) -> f32 = 0.0; host => crate::api_graphics::graphics_get;
    graphics_set(name: Str, value: f32) -> bool = false; host => crate::api_graphics::graphics_set;
    resolution_get(out: OptOut<AckeeVec2>); host => crate::api_graphics::resolution_get;
    resolution_set(width: u32, height: u32) -> bool = false;
        host => crate::api_graphics::resolution_set;
    mouse_delta(out: OptOut<AckeeVec2>); host => crate::api_graphics::mouse_delta;
    mouse_capture(captured: bool); host => crate::api_graphics::mouse_capture;
    save_peek(slot: Str, name: OptStr, out: OptOut<f64>) -> bool = false;
        host => crate::api_graphics::save_peek;
    quit(); host => crate::api_graphics::quit;
    setting_get(name: Str, out: OptOut<f64>) -> bool = false;
        host => crate::api_graphics::setting_get;
    setting_set(name: Str, value: f64); host => crate::api_graphics::setting_set;
    scene_reload(); host => crate::api_graphics::scene_reload;
    ui_rect(area: In<AckeeRect>, tint_: OptIn<AckeeColor>); host => crate::api_media::ui_rect;
    ui_text(x: f32, y: f32, size: f32, tint_: OptIn<AckeeColor>, align: u32, value: Str);
        host => crate::api_media::ui_text;
    ui_image(area: In<AckeeRect>, tint_: OptIn<AckeeColor>, path: Str) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_media::ui_image;
    particles_burst(entity: AckeeEntity, count: u32) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_media::particles_burst;
    particles_set_emitting(entity: AckeeEntity, emitting: bool) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_media::particles_set_emitting;
    animation_play(entity: AckeeEntity, name: Str, blend_seconds: f32, looping: bool) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_media::animation_play;
    animation_set_speed(entity: AckeeEntity, speed: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_media::animation_set_speed;
    animation_time(entity: AckeeEntity) -> f32 = -1.0; host => crate::api_media::animation_time;
    sprite_play(entity: AckeeEntity, name: Str) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_media::sprite_play;
    sprite_set_frame(entity: AckeeEntity, frame: u32) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_media::sprite_set_frame;
    sprite_set_color(entity: AckeeEntity, tint_: OptIn<AckeeColor>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_media::sprite_set_color;
    sprite_set_flip(entity: AckeeEntity, flip_x: bool, flip_y: bool) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_media::sprite_set_flip;
    profile_begin(name: OptStr); parallel => crate::api_media::profile_begin;
    profile_end(); parallel => crate::api_media::profile_end;
    fixed_tick() -> u64 = 0; host => crate::api_hierarchy::fixed_tick;
    fixed_step_seconds() -> f32 = 0.0; host => crate::api_hierarchy::fixed_step_seconds;
    get_local_transform(entity: AckeeEntity, out: Out<AckeeTransform>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_hierarchy::get_local_transform;
    set_local_transform(entity: AckeeEntity, value: In<AckeeTransform>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_hierarchy::set_local_transform;
    get_parent(entity: AckeeEntity) -> AckeeEntity = AckeeEntity::default(); host =>
        crate::api_hierarchy::get_parent;
    set_parent(entity: AckeeEntity, parent: AckeeEntity, keep_world_transform: bool) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_hierarchy::set_parent;
    child_count(entity: AckeeEntity) -> u32 = 0; host => crate::api_hierarchy::child_count;
    child_at(entity: AckeeEntity, index: u32) -> AckeeEntity = AckeeEntity::default(); host =>
        crate::api_hierarchy::child_at;
    string_assign(); manual => crate::api_reflect::string_assign;
    string_release(); manual => crate::api_reflect::string_release;
    array_resize(); manual => crate::api_reflect::array_resize;
    array_release(); manual => crate::api_reflect::array_release;
    call_function(); manual => crate::api_reflect::call_function;
    event_emit(entity: AckeeEntity, event: AbiStr, args: Values<u32>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_reflect::event_emit;
    component_get_field(); manual => crate::api_reflect::component_get_field;
    component_set_field(); manual => crate::api_reflect::component_set_field;
    physics_add_force(entity: AckeeEntity, force: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::physics_add_force;
    physics_add_force_at_point(entity: AckeeEntity, force: In<AckeeVec3>, point: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::physics_add_force_at_point;
    physics_add_torque(entity: AckeeEntity, torque: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::physics_add_torque;
    physics_apply_impulse_at_point(entity: AckeeEntity, impulse: In<AckeeVec3>, point: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::physics_apply_impulse_at_point;
    physics_apply_torque_impulse(entity: AckeeEntity, impulse: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::physics_apply_torque_impulse;
    angular_velocity_get(entity: AckeeEntity, out: Out<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::angular_velocity_get;
    angular_velocity_set(entity: AckeeEntity, value: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::angular_velocity_set;
    physics_layer_mask(name: Str) -> u32 = 0; host => crate::api_physics::physics_layer_mask;
    raycast_layers(origin: In<AckeeVec3>, direction: In<AckeeVec3>, max_distance: f32, exclude: AckeeEntity, mask: u32, out: OptOut<AckeeRayHit>) -> bool = false;
        host => crate::api_physics::raycast_layers;
    overlaps_layers(entity: AckeeEntity, mask: u32, out: SliceOut<AckeeEntity, u32>) -> u32 = 0;
        host => crate::api_physics::overlaps_layers;
    shape_cast(shape: In<AckeeShape>, position: In<AckeeVec3>, rotation: In<AckeeQuat>, direction: In<AckeeVec3>, max_distance: f32, exclude: AckeeEntity, mask: u32, out: OptOut<AckeeShapeHit>) -> bool = false;
        host => crate::api_physics::shape_cast;
    joint_get_position(entity: AckeeEntity, axis: u32, out: Out<f32>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::joint_get_position;
    joint_set_motor_target(entity: AckeeEntity, axis: u32, target_position: f32, target_velocity: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_physics::joint_set_motor_target;
    ragdoll_set_mode(entity: AckeeEntity, mode: u32, root_bone: OptStr, blend_seconds: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_ragdoll::ragdoll_set_mode;
    ragdoll_get_state(entity: AckeeEntity, out: Out<AckeeRagdollState>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_ragdoll::ragdoll_get_state;
    ragdoll_apply_impulse(entity: AckeeEntity, bone: u32, impulse: In<AckeeVec3>, point: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_ragdoll::ragdoll_apply_impulse;
    ragdoll_set_strength(entity: AckeeEntity, strength: f32, balance: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_ragdoll::ragdoll_set_strength;
    ragdoll_get_bone_transform(entity: AckeeEntity, bone: u32, out: Out<AckeeTransform>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_ragdoll::ragdoll_get_bone_transform;
    ragdoll_bone_index(entity: AckeeEntity, name: Str) -> i32 = -1; host =>
        crate::api_ragdoll::ragdoll_bone_index;
    ragdoll_get_up(entity: AckeeEntity, seconds: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_ragdoll::ragdoll_get_up;
    raycast_bone(origin: In<AckeeVec3>, direction: In<AckeeVec3>, max_distance: f32, exclude: AckeeEntity, mask: u32, out: OptOut<AckeeRayHit>, out_bone: OptOut<i32>) -> bool = false;
        host => crate::api_ragdoll::raycast_bone;
    net_mode() -> u32 = ACKEE_NET_STANDALONE; host => crate::api_net::net_mode;
    net_is_server() -> bool = false; host => crate::api_net::net_is_server;
    net_local_client() -> u32 = ACKEE_NET_SERVER; host => crate::api_net::net_local_client;
    net_has_authority(entity: AckeeEntity) -> bool = false; host =>
        crate::api_net::net_has_authority;
    net_is_locally_controlled(entity: AckeeEntity) -> bool = false; host =>
        crate::api_net::net_is_locally_controlled;
    net_owner(entity: AckeeEntity) -> u32 = ACKEE_NET_NO_OWNER; host => crate::api_net::net_owner;
    net_set_owner(entity: AckeeEntity, owner: u32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_net::net_set_owner;
    net_spawn(path: Str, position: OptIn<AckeeVec3>, owner: u32, out: OptOut<AckeeEntity>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_net::net_spawn;
    net_call_rpc(); manual => crate::api_reflect::net_call_rpc;
    terrain_height_at(x: f32, z: f32, out: OptOut<f32>) -> bool = false; host =>
        crate::api_terrain::terrain_height_at;
    terrain_normal_at(x: f32, z: f32, out: OptOut<AckeeVec3>) -> bool = false;
        host => crate::api_terrain::terrain_normal_at;
    terrain_layer_at(x: f32, z: f32, out_name: TextOut, out_name_length: OptOut<usize>) -> i32 = -1;
        host => crate::api_terrain::terrain_layer_at;
    camera_set_focus_distance(entity: AckeeEntity, metres: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_gameplay::camera_set_focus_distance;
    camera_set_exposure_compensation(entity: AckeeEntity, stops: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_gameplay::camera_set_exposure_compensation;
    material_parameter_set(name: Str, value: ArrayIn<f32, 4>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_gameplay::material_parameter_set;
    material_parameter_get(name: Str, value: ArrayOut<f32, 4>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_gameplay::material_parameter_get;
    animation_set_parameter(entity: AckeeEntity, name: Str, value: InValue) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::animation_set_parameter;
    animation_get_parameter(entity: AckeeEntity, name: Str, out: Out<AckeeValue>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::animation_get_parameter;
    animation_play_graph(entity: AckeeEntity, path: Str) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_characters::animation_play_graph;
    animation_state(entity: AckeeEntity, machine: Str, out: TextOut) -> usize = 0;
        host => crate::api_characters::animation_state;
    ik_set_target(entity: AckeeEntity, chain: Str, position: In<AckeeVec3>, rotation: OptIn<AckeeQuat>, weight: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::ik_set_target;
    ik_clear_target(entity: AckeeEntity, chain: Str) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_characters::ik_clear_target;
    ik_set_target_socket(entity: AckeeEntity, chain: Str, other: AckeeEntity, socket: Str, weight: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::ik_set_target_socket;
    look_at(entity: AckeeEntity, chain: Str, target: In<AckeeVec3>, weight: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::look_at;
    look_at_clear(entity: AckeeEntity, chain: Str) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_characters::look_at_clear;
    foot_placement_set(entity: AckeeEntity, enabled: bool) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_characters::foot_placement_set;
    socket_transform(entity: AckeeEntity, name: Str, out_position: OptOut<AckeeVec3>, out_rotation: OptOut<AckeeQuat>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::socket_transform;
    morph_set_weight(entity: AckeeEntity, name: Str, weight: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::morph_set_weight;
    morph_get_weight(entity: AckeeEntity, name: Str) -> f32 = 0.0; host =>
        crate::api_characters::morph_get_weight;
    face_set_weight(entity: AckeeEntity, name: Str, weight: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::face_set_weight;
    face_play_performance(entity: AckeeEntity, path: Str, looping: bool) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::face_play_performance;
    face_stop(entity: AckeeEntity) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_characters::face_stop;
    character_set_variant(entity: AckeeEntity, name: Str) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_characters::character_set_variant;
    animation_event_count(entity: AckeeEntity) -> u32 = 0;
        host => crate::api_characters::animation_event_count;
    animation_event(entity: AckeeEntity, index: u32, clip_out: TextOut, name_out: TextOut, out_clip_len: OptOut<usize>, out_name_len: OptOut<usize>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::animation_event;
    wind_set(wind: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_characters::wind_set;
    wind_get(out: Out<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::wind_get;
    weather_get(out: Out<AckeeWeather>) -> bool = false; host => crate::api_weather::weather_get;
    weather_set(targets: In<AckeeWeather>, seconds: f32) -> bool = false;
        host => crate::api_weather::weather_set;
    weather_set_preset(name: Str, seconds: f32) -> bool = false; host =>
        crate::api_weather::weather_set_preset;
    time_of_day_get() -> f32 = 0.0; host => crate::api_weather::time_of_day_get;
    time_of_day_set(hours: f32) -> bool = false; host => crate::api_weather::time_of_day_set;
    sun_direction(out: Out<AckeeVec3>) -> bool = false; host => crate::api_weather::sun_direction;
    weather_event_count() -> u32 = 0; host => crate::api_weather::weather_event_count;
    weather_event(index: u32, out: Out<AckeeWeatherEvent>) -> bool = false;
        host => crate::api_weather::weather_event;
    sound_play_loop(path: Str, volume: f32) -> u32 = 0; host => crate::api_weather::sound_play_loop;
    sound_set_volume(handle: u32, volume: f32); host => crate::api_weather::sound_set_volume;
    sound_stop(handle: u32, fade_seconds: f32); host => crate::api_weather::sound_stop;
    scene_load(path: Str) -> AckeeStatus = ACKEE_ERROR; host => crate::api_graphics::scene_load;
    pad_count() -> u32 = 0; parallel => crate::api_input::pad_count;
    pad_connected(pad: u32) -> bool = false; parallel => crate::api_input::pad_connected;
    pad_button_down(pad: u32, button: u32) -> bool = false;
        parallel => crate::api_input::pad_button_down;
    pad_button_pressed(pad: u32, button: u32) -> bool = false;
        parallel => crate::api_input::pad_button_pressed;
    pad_button_released(pad: u32, button: u32) -> bool = false;
        parallel => crate::api_input::pad_button_released;
    pad_axis(pad: u32, axis: u32) -> f32 = 0.0; parallel => crate::api_input::pad_axis;
    pad_stick(pad: u32, stick: u32, out: OptOut<AckeeVec2>);
        parallel => crate::api_input::pad_stick;
    pad_family(pad: u32) -> u32 = ACKEE_PAD_FAMILY_NONE; parallel => crate::api_input::pad_family;
    pad_rumble(pad: u32, strong: f32, weak: f32, seconds: f32) -> bool = false; host =>
        crate::api_input::pad_rumble;
    pad_set_deadzones(stick_deadzone: f32, trigger_threshold: f32); host =>
        crate::api_input::pad_set_deadzones;
    last_input_device() -> u32 = ACKEE_INPUT_DEVICE_KEYBOARD_MOUSE; parallel =>
        crate::api_input::last_input_device;
    input_binding_name(name: Str, device: u32, index: u32, out: TextOut) -> usize = 0;
        parallel => crate::api_input::input_binding_name;
    mouse_wheel(out: OptOut<AckeeVec2>); parallel => crate::api_input::mouse_wheel;
    nav_agent(name: Str) -> i32 = -1; parallel => crate::api_nav::nav_agent;
    nav_find_path(agent: i32, from: In<AckeeVec3>, to: In<AckeeVec3>, out: SliceOut<AckeeNavPoint, u32>, count: OptOut<u32>) -> u32 = ACKEE_NAV_PATH_NONE;
        parallel => crate::api_nav::nav_find_path;
    nav_nearest_point(agent: i32, point: In<AckeeVec3>, extents: In<AckeeVec3>, out: OptOut<AckeeVec3>) -> bool = false;
        parallel => crate::api_nav::nav_nearest_point;
    nav_random_point(agent: i32, center: In<AckeeVec3>, radius: f32, seed: u64, out: OptOut<AckeeVec3>) -> bool = false;
        parallel => crate::api_nav::nav_random_point;
    nav_raycast(agent: i32, from: In<AckeeVec3>, to: In<AckeeVec3>, out: OptOut<AckeeNavHit>) -> bool = false;
        parallel => crate::api_nav::nav_raycast;
    nav_height(agent: i32, point: In<AckeeVec3>, out: OptOut<f32>) -> bool = false;
        parallel => crate::api_nav::nav_height;
    nav_area(name: Str) -> i32 = -1; parallel => crate::api_nav::nav_area;
    nav_set_area_cost(agent: i32, area: i32, cost: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_nav::nav_set_area_cost;
    nav_set_link_enabled(link: AckeeEntity, enabled: bool) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_nav::nav_set_link_enabled;
    nav_rebuild(min: In<AckeeVec3>, max: In<AckeeVec3>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_nav::nav_rebuild;
    nav_version() -> u64 = 0; parallel => crate::api_nav::nav_version;
    nav_path_stale(agent: i32, points: Slice<AckeeNavPoint, u32>, version: u64) -> bool = false;
        parallel => crate::api_nav::nav_path_stale;
    sound_set_reverb(bus_index: u32, mix: f32, feedback: f32, damping: f32, pre_delay: f32, seconds: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::sound_set_reverb;
    sound_clear_reverb(bus_index: u32, seconds: f32) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_audio::sound_clear_reverb;
    window_mode_get(out: OptOut<AckeeWindowMode>) -> bool = false;
        parallel => crate::api_display::window_mode_get;
    window_mode_set(asked: In<AckeeWindowMode>) -> bool = false; host =>
        crate::api_display::window_mode_set;
    monitor_count() -> u32 = 0; parallel => crate::api_display::monitor_count;
    monitor_get(index: u32, out: OptOut<AckeeMonitor>, name_out: TextOut, out_name_len: OptOut<usize>) -> bool = false;
        parallel => crate::api_display::monitor_get;
    display_mode_count(monitor: u32) -> u32 = 0; parallel => crate::api_display::display_mode_count;
    display_mode_get(monitor: u32, index: u32, out: OptOut<AckeeDisplayMode>) -> bool = false;
        parallel => crate::api_display::display_mode_get;
    consent_get(kind: u32) -> i32 = ACKEE_CONSENT_UNSET;
        parallel => crate::api_privacy::consent_get;
    consent_set(kind: u32, granted: bool) -> bool = false; host => crate::api_privacy::consent_set;
    crash_reports_pending() -> u32 = 0; parallel => crate::api_privacy::crash_reports_pending;
    sound_play_at(path: Str, position: In<AckeeVec3>, volume: f32, spatial: OptIn<AckeeSoundSpatial>) -> u32 = 0;
        host => crate::api_audio::sound_play_at;
    sound_attach(handle: u32, entity: AckeeEntity) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_audio::sound_attach;
    ui_font(path: Str) -> u32 = ACKEE_FONT_DEFAULT; host => crate::api_media::ui_font;
    ui_text_box(font: u32, x: f32, y: f32, size: f32, max_width: f32, tint_: OptIn<AckeeColor>, align: u32, value: Str);
        host => crate::api_media::ui_text_box;
    ui_measure_text(font: u32, size: f32, value: OptStr, max_width: f32, out: OptOut<AckeeVec2>);
        parallel => crate::api_media::ui_measure_text;
    ui_set_clip(area: OptIn<AckeeRect>); host => crate::api_media::ui_set_clip;
    input_text(out: TextOut) -> usize = 0; parallel => crate::api_input::input_text;
    input_text_capture(on: bool); host => crate::api_input::input_text_capture;
    input_key_label(key: u32, out: TextOut) -> usize = 0;
        parallel => crate::api_input::input_key_label;
    debug_line(from: In<AckeeVec3>, to: In<AckeeVec3>, color: OptIn<AckeeColor>, on_top: bool);
        host => crate::api_debug::debug_line;
    time_set_paused(paused: bool) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_time::time_set_paused;
    time_set_scale(scale: f32) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_time::time_set_scale;
    time_real_delta() -> f32 = 0.0; parallel => crate::api_time::time_real_delta;
    time_paused() -> bool = false; parallel => crate::api_time::time_paused;
    time_scale() -> f32 = 1.0; parallel => crate::api_time::time_scale;
    asset_preload(path: Str) -> AckeeStatus = ACKEE_ERROR; host => crate::api_time::asset_preload;
    asset_state(path: Str) -> u32 = ACKEE_ASSET_NONE; parallel => crate::api_time::asset_state;
    foot_features_set(entity: AckeeEntity, foot: Bytes, features: u32, enabled: bool) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::foot_features_set;
    foot_state(entity: AckeeEntity, foot: Str, out: Out<AckeeFootState>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_characters::foot_state;
    event_bind(source: AckeeEntity, event: NonNullAbiStr, listener: AckeeEntity, component: NonNullAbiStr, function: NonNullAbiStr) -> AckeeStatus = ACKEE_ERROR;
        host => crate::bindings::event_bind;
    event_unbind(source: AckeeEntity, event: NonNullAbiStr, listener: AckeeEntity, component: NonNullAbiStr, function: NonNullAbiStr) -> AckeeStatus = ACKEE_ERROR;
        host => crate::bindings::event_unbind;
    component_has(entity: AckeeEntity, component: NonNullAbiStr) -> bool = false;
        host => crate::bindings::component_has;
    component_add(entity: AckeeEntity, component: NonNullAbiStr) -> AckeeStatus = ACKEE_ERROR;
        host => crate::bindings::component_add;
    component_remove(entity: AckeeEntity, component: NonNullAbiStr) -> AckeeStatus = ACKEE_ERROR;
        host => crate::bindings::component_remove;
    entities_with_component(component: NonNullAbiStr, out: SliceOut<AckeeEntity, u32>) -> u32 = 0;
        host => crate::bindings::entities_with_component;
    audio_bus_volume_set(bus_index: u32, volume: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::audio_bus_volume_set;
    audio_bus_volume_get(bus_index: u32) -> f32 = 1.0;
        host => crate::api_audio::audio_bus_volume_get;
    overlap_sphere(center: In<AckeeVec3>, radius: f32, mask: u32, out: SliceOut<AckeeEntity, u32>) -> u32 = 0;
        host => crate::api_physics::overlap_sphere;
    overlap_box(center: In<AckeeVec3>, half_extents: In<AckeeVec3>, rotation: In<AckeeQuat>, mask: u32, out: SliceOut<AckeeEntity, u32>) -> u32 = 0;
        host => crate::api_physics::overlap_box;
    overlap_capsule(center: In<AckeeVec3>, half_height: f32, radius: f32, rotation: In<AckeeQuat>, mask: u32, out: SliceOut<AckeeEntity, u32>) -> u32 = 0;
        host => crate::api_physics::overlap_capsule;
    character_resize(entity: AckeeEntity, half_height: f32) -> bool = false; host =>
        crate::api_gameplay::character_resize;
    audio_bus_find(name: Str) -> i32 = -1; free => crate::api_audio::audio_bus_find;
    audio_bus_filter_set(bus_index: u32, low_pass: f32, high_pass: f32, time: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::audio_bus_filter_set;
    audio_snapshot_blend(name: Str, weight: f32, time: f32) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_audio::audio_snapshot_blend;
    sound_filter_set(handle: u32, low_pass: f32, high_pass: f32, time: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::sound_filter_set;
    sound_container_play(path: Str, volume: f32) -> u32 = 0; host =>
        crate::api_audio::sound_container_play;
    sound_container_play_at(path: Str, position: In<AckeeVec3>, volume: f32) -> u32 = 0;
        host => crate::api_audio::sound_container_play_at;
    music_play(path: OptStr, at: u32, fade: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::music_play;
    music_stinger(path: OptStr, at: u32, volume: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::music_stinger;
    music_intensity_set(value: f32, time: f32); host => crate::api_audio::music_intensity_set;
    music_stop(at: u32, fade: f32); host => crate::api_audio::music_stop;
    sequence_play(path: Str) -> u32 = 0; host => crate::api_action::sequence_play;
    sequence_stop(handle: u32) -> bool = false; host => crate::api_action::sequence_stop;
    sequence_time(handle: u32) -> f32 = -1.0; host => crate::api_action::sequence_time;
    montage_play(entity: AckeeEntity, slot: Str, montage: Str, section: Str) -> u32 = 0;
        host => crate::api_action::montage_play;
    montage_stop(entity: AckeeEntity, slot: Str, seconds: f32) -> bool = false; host =>
        crate::api_action::montage_stop;
    montage_jump(entity: AckeeEntity, slot: Str, section: Str) -> bool = false; host =>
        crate::api_action::montage_jump;
    montage_state(entity: AckeeEntity, id: u32) -> u32 = ACKEE_MONTAGE_UNKNOWN; host =>
        crate::api_action::montage_state;
    property_clip_play(entity: AckeeEntity, path: Str) -> AckeeStatus = ACKEE_ERROR; host =>
        crate::api_action::property_clip_play;
    property_clip_stop(entity: AckeeEntity) -> bool = false; host =>
        crate::api_action::property_clip_stop;
    scene_add(path: Str) -> u32 = 0; host => crate::api_scenes::scene_add;
    scene_remove(handle: u32) -> bool = false; host => crate::api_scenes::scene_remove;
    scene_added_state(handle: u32) -> u32 = ACKEE_SCENE_NONE; host =>
        crate::api_scenes::scene_added_state;
    scene_change(path: Str) -> AckeeStatus = ACKEE_ERROR; host => crate::api_scenes::scene_change;
    scene_change_progress() -> f32 = -1.0; host => crate::api_scenes::scene_change_progress;
    achievement_unlock(id: Str) -> bool = false; host => crate::api_storefront::achievement_unlock;
    achievement_unlocked(id: Str) -> bool = false; host =>
        crate::api_storefront::achievement_unlocked;
    stat_set(name: Str, value: f64) -> bool = false; host => crate::api_storefront::stat_set;
    stat_get(name: Str, out: OptOut<f64>) -> bool = false; host => crate::api_storefront::stat_get;
    leaderboard_submit(board: Str, score: i64); host => crate::api_storefront::leaderboard_submit;
    presence_set(key: Str, value: Str); host => crate::api_storefront::presence_set;
    overlay_active() -> bool = false; host => crate::api_storefront::overlay_active;
    lobby_create(max_members: u32, public: bool) -> u64 = 0; host =>
        crate::api_storefront::lobby_create;
    lobby_join(id: u64) -> bool = false; host => crate::api_storefront::lobby_join;
    lobby_leave(); host => crate::api_storefront::lobby_leave;
    lobby_invite() -> bool = false; host => crate::api_storefront::lobby_invite;
    lobby_take_invite() -> u64 = 0; host => crate::api_storefront::lobby_take_invite;
    net_host_relay() -> AckeeStatus = ACKEE_ERROR; host => crate::api_storefront::net_host_relay;
    net_join_relay() -> AckeeStatus = ACKEE_ERROR; host => crate::api_storefront::net_join_relay;
    test_fail(message: OptStr); host => crate::api_storefront::test_fail;
    test_pass(); host => crate::api_storefront::test_pass;
    blackboard_get_bool(entity: AckeeEntity, key: Str, out: OptOut<bool>) -> bool = false; host =>
        crate::api_agents::blackboard_get_bool;
    blackboard_get_int(entity: AckeeEntity, key: Str, out: OptOut<i32>) -> bool = false; host =>
        crate::api_agents::blackboard_get_int;
    blackboard_get_float(entity: AckeeEntity, key: Str, out: OptOut<f32>) -> bool = false; host =>
        crate::api_agents::blackboard_get_float;
    blackboard_get_vector(entity: AckeeEntity, key: Str, out: OptOut<AckeeVec3>) -> bool = false;
        host => crate::api_agents::blackboard_get_vector;
    blackboard_get_entity(entity: AckeeEntity, key: Str, out: OptOut<AckeeEntity>) -> bool = false;
        host => crate::api_agents::blackboard_get_entity;
    blackboard_get_name(entity: AckeeEntity, key: Str, out: TextOut, written: OptOut<usize>) -> bool = false;
        host => crate::api_agents::blackboard_get_name;
    blackboard_set_bool(entity: AckeeEntity, key: Str, value: bool) -> bool = false; host =>
        crate::api_agents::blackboard_set_bool;
    blackboard_set_int(entity: AckeeEntity, key: Str, value: i32) -> bool = false; host =>
        crate::api_agents::blackboard_set_int;
    blackboard_set_float(entity: AckeeEntity, key: Str, value: f32) -> bool = false; host =>
        crate::api_agents::blackboard_set_float;
    blackboard_set_vector(entity: AckeeEntity, key: Str, value: In<AckeeVec3>) -> bool = false;
        host => crate::api_agents::blackboard_set_vector;
    blackboard_set_entity(entity: AckeeEntity, key: Str, value: AckeeEntity) -> bool = false;
        host => crate::api_agents::blackboard_set_entity;
    blackboard_set_name(entity: AckeeEntity, key: Str, value: Str) -> bool = false; host =>
        crate::api_agents::blackboard_set_name;
    blackboard_clear(entity: AckeeEntity, key: Str) -> bool = false; host =>
        crate::api_agents::blackboard_clear;
    blackboard_is_set(entity: AckeeEntity, key: Str) -> bool = false; host =>
        crate::api_agents::blackboard_is_set;
    behaviour_start(entity: AckeeEntity, path: Str) -> bool = false; host =>
        crate::api_agents::behaviour_start;
    behaviour_set_running(entity: AckeeEntity, running: bool) -> bool = false; host =>
        crate::api_agents::behaviour_set_running;
    behaviour_running(entity: AckeeEntity) -> bool = false; host =>
        crate::api_agents::behaviour_running;
    behaviour_task(entity: AckeeEntity, out: TextOut) -> usize = 0; host =>
        crate::api_agents::behaviour_task;
    behaviour_finish_task(entity: AckeeEntity, name: Str, succeeded: bool) -> bool = false; host =>
        crate::api_agents::behaviour_finish_task;
    perception_noise(position: In<AckeeVec3>, loudness: f32, instigator: AckeeEntity); host =>
        crate::api_agents::perception_noise;
    perception_damage(victim: AckeeEntity, instigator: AckeeEntity, amount: f32); host =>
        crate::api_agents::perception_damage;
    perception_target(entity: AckeeEntity) -> AckeeEntity = AckeeEntity::default(); host =>
        crate::api_agents::perception_target;
    perception_sense(entity: AckeeEntity, source: AckeeEntity) -> u32 = ACKEE_SENSE_NONE; host =>
        crate::api_agents::perception_sense;
    perception_forget(entity: AckeeEntity) -> bool = false; host =>
        crate::api_agents::perception_forget;
    env_query(entity: AckeeEntity, path: Str, out: SliceOut<AckeeQueryItem, u32>, count: OptOut<u32>) -> bool = false;
        host => crate::api_agents::env_query;
    vehicle_set_input(entity: AckeeEntity, input: In<AckeeVehicleInput>) -> bool = false;
        host => crate::api_vehicles::vehicle_set_input;
    vehicle_state(entity: AckeeEntity, out: OptOut<AckeeVehicleState>) -> bool = false; host =>
        crate::api_vehicles::vehicle_state;
    vehicle_wheel(entity: AckeeEntity, wheel: u32, out: OptOut<AckeeVehicleWheel>) -> bool = false;
        host => crate::api_vehicles::vehicle_wheel;
    sky_set(p: OptBytes) -> bool = false; host => crate::api_sky::sky_set;
    sky_blend(p: OptBytes, seconds: f32) -> bool = false; host => crate::api_sky::sky_blend;
    sky_rotation(degrees: f32); host => crate::api_sky::sky_rotation;
    sky_exposure(ev: f32); host => crate::api_sky::sky_exposure;
    terrain_biome_at(x: f32, z: f32, name: TextOut, length: OptOut<usize>) -> i32 = -1;
        host => crate::api_terrain_gen::terrain_biome_at;
    terrain_scatter_near(layer: Str, center: AckeeVec3, radius: f32, out: SliceOut<AckeeScatterPoint, u32>) -> u32 = 0;
        host => crate::api_terrain_gen::terrain_scatter_near;
    water_height_at(x: f32, z: f32, out: OptOut<f32>) -> bool = false;
        host => crate::api_water::water_height_at;
    water_depth_at(x: f32, z: f32, out: OptOut<f32>) -> bool = false;
        host => crate::api_water::water_depth_at;
    water_flow_at(x: f32, z: f32, out: OptOut<AckeeVec3>) -> bool = false;
        host => crate::api_water::water_flow_at;
    buoyancy_set(entity: AckeeEntity, density: f32, linear_drag: f32, angular_drag: f32) -> bool = false;
        host => crate::api_water::buoyancy_set;
    in_water(entity: AckeeEntity) -> bool = false; host => crate::api_water::in_water;
    weather_at(at: AckeeVec3, out: OptOut<AckeeWeatherSample>) -> bool = false;
        host => crate::api_weather_map::weather_at;
    weather_storm_spawn(x: f32, z: f32, cell: OptIn<AckeeStormCell>) -> u64 = 0;
        host => crate::api_weather_map::weather_storm_spawn;
    weather_storms(out: SliceOut<AckeeStorm, u32>) -> u32 = 0;
        host => crate::api_weather_map::weather_storms;
    weather_forecast_set(path: Str) -> bool = false;
        host => crate::api_weather_map::weather_forecast_set;
    season_get(out: OptOut<AckeeSeason>) -> bool = false;
        host => crate::api_weather_map::season_get;
    tag_add(entity: AckeeEntity, tag: Str) -> bool = false;
        own(entity) => crate::api_frameworks::tag_add;
    tag_remove(entity: AckeeEntity, tag: Str) -> bool = false;
        own(entity) => crate::api_frameworks::tag_remove;
    tag_has(entity: AckeeEntity, tag: Str) -> bool = false; parallel =>
        crate::api_frameworks::tag_has;
    attribute_get(entity: AckeeEntity, name: Str, out: OptOut<f32>) -> bool = false;
        parallel => crate::api_frameworks::attribute_get;
    attribute_base(entity: AckeeEntity, name: Str, out: OptOut<f32>) -> bool = false;
        parallel => crate::api_frameworks::attribute_base;
    attribute_set_base(entity: AckeeEntity, name: Str, value: f32) -> bool = false;
        own(entity) => crate::api_frameworks::attribute_set_base;
    effect_apply(entity: AckeeEntity, path: Str, predicted: bool) -> u64 = 0; host =>
        crate::api_frameworks::effect_apply;
    effect_remove(entity: AckeeEntity, id: u64) -> bool = false; host =>
        crate::api_frameworks::effect_remove;
    effect_settle(entity: AckeeEntity, id: u64, accepted: bool) -> bool = false; host =>
        crate::api_frameworks::effect_settle;
    table_get(cell: OptInText<AckeeTableRef>, out: OptOut<AckeeTableCell>) -> bool = false;
        host => crate::api_frameworks::table_get;
    table_text(cell: InText<AckeeTableRef>, out: TextOut<u32>) -> u32 = 0;
        host => crate::api_frameworks::table_text;
    table_rows(path: Str) -> u32 = 0; host => crate::api_frameworks::table_rows;
    table_row_key(path: Str, index: u32, out: TextOut<u32>) -> u32 = 0;
        host => crate::api_frameworks::table_row_key;
    smart_object_find(query: Str, near: AckeeVec3, radius: f32, out: SliceOut<AckeeSmartSlot, u32>) -> u32 = 0;
        parallel => crate::api_frameworks::smart_object_find;
    smart_object_claim(object: AckeeEntity, slot: u32, user: AckeeEntity) -> bool = false; host =>
        crate::api_frameworks::smart_object_claim;
    smart_object_release(object: AckeeEntity, slot: u32, user: AckeeEntity) -> bool = false; host =>
        crate::api_frameworks::smart_object_release;
    input_context_push(name: Str) -> bool = false; host =>
        crate::api_frameworks::input_context_push;
    input_context_pop(name: Str) -> bool = false; host => crate::api_frameworks::input_context_pop;
    input_vector(name: Str) -> AckeeVec2 = AckeeVec2::default();
        parallel => crate::api_frameworks::input_vector;
    input_rebind(context: Str, action: Str) -> bool = false;
        host => crate::api_frameworks::input_rebind;
    input_rebind_reset(context: Str, action: Str) -> bool = false;
        host => crate::api_frameworks::input_rebind_reset;
    world_origin_get(out: OptOut<AckeeWorldOrigin>) -> bool = false;
        parallel => crate::api_world_origin::world_origin_get;
    world_origin_rebase(x: f64, y: f64, z: f64) -> bool = false;
        host => crate::api_world_origin::world_origin_rebase;
    ui_rounded_rect(area: In<AckeeRect>, radius: f32, tint_: OptIn<AckeeColor>);
        host => crate::api_ui::ui_rounded_rect;
    ui_border(area: In<AckeeRect>, width: f32, radius: f32, tint_: OptIn<AckeeColor>);
        host => crate::api_ui::ui_border;
    ui_linear_gradient(area: In<AckeeRect>, angle: f32, from: OptIn<AckeeColor>, to: OptIn<AckeeColor>);
        host => crate::api_ui::ui_linear_gradient;
    ui_radial_gradient(area: In<AckeeRect>, inner: OptIn<AckeeColor>, outer: OptIn<AckeeColor>);
        host => crate::api_ui::ui_radial_gradient;
    ui_nine_slice(area: In<AckeeRect>, path: Str, slice: In<AckeeRect>, borders: In<AckeeRect>, tint_: OptIn<AckeeColor>);
        host => crate::api_ui::ui_nine_slice;
    ui_quad(center: In<AckeeVec2>, size: In<AckeeVec2>, rotation: f32, tint_: OptIn<AckeeColor>, path: Bytes, uv: OptIn<AckeeRect>);
        host => crate::api_ui::ui_quad;
    ui_rich_text(position: In<AckeeVec2>, size: f32, tint_: OptIn<AckeeColor>, align: u32, font: u32, bold_font: u32, value: Str);
        host => crate::api_ui::ui_rich_text;
    text_get(key: Str, args: StrPairs<usize>, out: TextOut) -> usize = 0;
        host => crate::api_ui::text_get;
    locale_get(out: TextOut) -> usize = 0; host => crate::api_ui::locale_get;
    caption_show(speaker: Str, value: Str, seconds: f32) -> bool = false;
        host => crate::api_ui::caption_show;
    ui_world_target(entity: AckeeEntity) -> bool = false; host => crate::api_ui::ui_world_target;
    ui_world_hit(entity: AckeeEntity, out: OptOut<AckeeVec2>) -> bool = false;
        own(entity) => crate::api_ui::ui_world_hit;
    players_set_joining(on: bool); host => crate::api_players::players_set_joining;
    player_count() -> u32 = 0; parallel => crate::api_players::player_count;
    player_info(player: u32, out: OptOut<AckeePlayerInfo>) -> bool = false;
        parallel => crate::api_players::player_info;
    player_remove(player: u32) -> bool = false; host => crate::api_players::player_remove;
    player_events(out: SliceOut<AckeePlayerEvent, u32>) -> u32 = 0;
        parallel => crate::api_players::player_events;
    player_action_down(player: u32, action: Str) -> bool = false;
        parallel => crate::api_players::player_action_down;
    player_action_pressed(player: u32, action: Str) -> bool = false;
        parallel => crate::api_players::player_action_pressed;
    player_axis(player: u32, axis: Str) -> f32 = 0.0; parallel => crate::api_players::player_axis;
    player_vector(player: u32, name: Str, out: OptOut<AckeeVec2>) -> bool = false;
        parallel => crate::api_players::player_vector;
    player_context_push(player: u32, context: Str) -> bool = false;
        host => crate::api_players::player_context_push;
    player_context_pop(player: u32, context: Str) -> bool = false;
        host => crate::api_players::player_context_pop;
    player_rebind(player: u32, context: Str, action: Str) -> bool = false;
        host => crate::api_players::player_rebind;
    player_rumble(player: u32, strong: f32, weak: f32, seconds: f32) -> bool = false; host =>
        crate::api_players::player_rumble;
    pad_capabilities(pad: u32) -> u32 = 0; parallel => crate::api_players::pad_capabilities;
    pad_motion(pad: u32, out: OptOut<AckeePadMotion>) -> bool = false;
        parallel => crate::api_players::pad_motion;
    pad_trigger_effect(pad: u32, right: bool, raw: In<AckeeTriggerEffect>) -> bool = false;
        host => crate::api_players::pad_trigger_effect;
    pad_haptic(pad: u32, right: bool, strength: f32, seconds: f32) -> bool = false; host =>
        crate::api_players::pad_haptic;
    steam_deck() -> bool = false; parallel => crate::api_players::steam_deck;
    voice_set_mode(mode: u32) -> bool = false; host => crate::api_connection::voice_set_mode;
    voice_set_push_to_talk(held: bool); host => crate::api_connection::voice_set_push_to_talk;
    voice_set_muted(muted: bool); host => crate::api_connection::voice_set_muted;
    voice_mute_player(client: u32, muted: bool); host => crate::api_connection::voice_mute_player;
    voice_set_volume(client: u32, volume: f32); host => crate::api_connection::voice_set_volume;
    voice_set_range(metres: f32); host => crate::api_connection::voice_set_range;
    voice_talking(client: u32) -> bool = false; host => crate::api_connection::voice_talking;
    voice_sending() -> bool = false; host => crate::api_connection::voice_sending;
    net_connection_events(out: SliceOut<AckeeConnectionEvent, u32>) -> u32 = 0;
        host => crate::api_connection::net_connection_events;
    net_reconnecting() -> bool = false; host => crate::api_connection::net_reconnecting;
    destruction_damage_at(point: AckeeVec3, radius: f32, amount: f32) -> u32 = 0; host =>
        crate::api_destruction::destruction_damage_at;
    destructible_damage(entity: AckeeEntity, point: AckeeVec3, radius: f32, amount: f32) -> u32 = 0;
        host => crate::api_destruction::destructible_damage;
    destructible_shatter(entity: AckeeEntity) -> u32 = 0; host =>
        crate::api_destruction::destructible_shatter;
    destructible_state(entity: AckeeEntity, out: OptOut<AckeeDestructibleState>) -> bool = false;
        host => crate::api_destruction::destructible_state;
    destructible_hash(entity: AckeeEntity) -> u64 = 0; host =>
        crate::api_destruction::destructible_hash;
    soft_body_impulse(entity: AckeeEntity, point: AckeeVec3, radius: f32, impulse: AckeeVec3) -> bool = false;
        host => crate::api_destruction::soft_body_impulse;
    soft_body_volume(entity: AckeeEntity) -> f32 = -1.0; host =>
        crate::api_destruction::soft_body_volume;
    soft_body_set_compliance(entity: AckeeEntity, edge: f32, volume: f32) -> bool = false; host =>
        crate::api_destruction::soft_body_set_compliance;
    vat_member_count(entity: AckeeEntity) -> u32 = 0; host =>
        crate::api_render_extras::vat_member_count;
    vat_member(entity: AckeeEntity, member: u32, out: OptOut<AckeeVatMember>) -> bool = false;
        host => crate::api_render_extras::vat_member;
    vat_set_member(entity: AckeeEntity, member: u32, value: In<AckeeVatMember>) -> bool = false;
        host => crate::api_render_extras::vat_set_member;
    vat_add_member(entity: AckeeEntity, value: In<AckeeVatMember>) -> u32 = ACKEE_NO_MEMBER;
        host => crate::api_render_extras::vat_add_member;
    vat_play(entity: AckeeEntity, member: u32, clip: Str, time: f32, speed: f32) -> bool = false;
        host => crate::api_render_extras::vat_play;
    post_effect_set(effect: Str, parameter: Str, x: f32, y: f32, z: f32, w: f32) -> bool = false;
        host => crate::api_render_extras::post_effect_set;
    post_effect_get(effect: Str, parameter: Str, out: OptArrayOut<f32, 4>) -> bool = false;
        host => crate::api_render_extras::post_effect_get;
    post_effect_enable(effect: Str, enabled: bool) -> bool = false; host =>
        crate::api_render_extras::post_effect_enable;
    synth_play(path: Str, volume: f32) -> u32 = 0; host => crate::api_synth::synth_play;
    synth_play_at(path: Str, position: In<AckeeVec3>, volume: f32) -> u32 = 0;
        host => crate::api_synth::synth_play_at;
    synth_set(synth: u32, parameter: Str, value: f32) -> bool = false; host =>
        crate::api_synth::synth_set;
    synth_get(synth: u32, parameter: Str, out: OptOut<f32>) -> bool = false;
        host => crate::api_synth::synth_get;
    synth_trigger(synth: u32, trigger: Str) -> bool = false; host =>
        crate::api_synth::synth_trigger;
    synth_set_position(synth: u32, position: In<AckeeVec3>) -> bool = false;
        host => crate::api_synth::synth_set_position;
    synth_stop(synth: u32, seconds: f32) -> bool = false; host => crate::api_synth::synth_stop;
    synth_playing(synth: u32) -> bool = false; host => crate::api_synth::synth_playing;
    fbik_set_effector(entity: AckeeEntity, effector: Str, position: In<AckeeVec3>, rotation: OptIn<AckeeQuat>, weight: f32) -> bool = false;
        host => crate::api_full_body::fbik_set_effector;
    fbik_pin_effector(entity: AckeeEntity, effector: Str, weight: f32) -> bool = false; host =>
        crate::api_full_body::fbik_pin_effector;
    fbik_clear_effector(entity: AckeeEntity, effector: Str) -> bool = false; host =>
        crate::api_full_body::fbik_clear_effector;
    fbik_set_joint(entity: AckeeEntity, joint: Str, stiffness: f32, max_degrees: f32) -> bool = false;
        host => crate::api_full_body::fbik_set_joint;
    fbik_set_body(entity: AckeeEntity, body_pull: f32, lean: f32) -> bool = false; host =>
        crate::api_full_body::fbik_set_body;
    fbik_effector_error(entity: AckeeEntity, effector: Str, out: OptOut<f32>) -> bool = false;
        host => crate::api_full_body::fbik_effector_error;
    component_require(component: Str, required: Str) -> bool = false;
        host => crate::api_reactivity::component_require;
    observer_add(observer: AckeeEntity, component: Str, function: Str, kind: u32, subject: Str) -> u32 = 0;
        host => crate::api_reactivity::observer_add;
    observer_remove(id: u32) -> bool = false; host => crate::api_reactivity::observer_remove;
    event_trigger(entity: AckeeEntity, event: Str) -> bool = false; host =>
        crate::api_reactivity::event_trigger;
    crowd_agent_count(entity: AckeeEntity) -> u32 = 0; host =>
        crate::api_crowd_agents::crowd_agent_count;
    crowd_arrived_count(entity: AckeeEntity) -> u32 = 0; host =>
        crate::api_crowd_agents::crowd_arrived_count;
    crowd_agent_add(entity: AckeeEntity, position: In<AckeeVec3>, goal: In<AckeeVec3>) -> u32 = ACKEE_NO_CROWD_AGENT;
        host => crate::api_crowd_agents::crowd_agent_add;
    crowd_agent_remove(entity: AckeeEntity, agent: u32) -> bool = false; host =>
        crate::api_crowd_agents::crowd_agent_remove;
    crowd_agent_set_goal(entity: AckeeEntity, agent: u32, goal: In<AckeeVec3>) -> bool = false;
        host => crate::api_crowd_agents::crowd_agent_set_goal;
    crowd_agent(entity: AckeeEntity, agent: u32, out: OptOut<AckeeCrowdAgent>) -> bool = false;
        host => crate::api_crowd_agents::crowd_agent;
    net_set_host_migration(on: bool) -> bool = false;
        host => crate::api_net::net_set_host_migration;
    net_host_migration() -> bool = false; parallel => crate::api_net::net_host_migration;
    platform_services_reason(out: TextOut) -> usize = 0;
        parallel => crate::api_storefront::platform_services_reason;
    save_delete(slot: Str) -> bool = false; host => crate::api_storefront::save_delete;
    sky_image_weight(weight: f32); host => crate::api_sky::sky_image_weight;
    sky_night_set(milky_way: f32, moon_phase: bool); host => crate::api_sky::sky_night_set;
    audio_bus_eq_set(bus_index: u32, band: u32, freq_hz: f32, gain_db: f32, q: f32, time: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::audio_bus_eq_set;
    sound_eq_set(sound: u32, band: u32, freq_hz: f32, gain_db: f32, q: f32, time: f32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_audio::sound_eq_set;
    weather_lens_drops_set(enabled: bool); host => crate::api_weather::weather_lens_drops_set;
    weather_lens_drops_get() -> bool = false; host => crate::api_weather::weather_lens_drops_get;
    input_bindings_get(context: Str, action: Str, out: SliceOut<AckeeBinding, u32>) -> u32 = 0;
        parallel => crate::api_frameworks::input_bindings_get;
    input_bindings_set(context: Str, action: Str, bindings: StrictSlice<AckeeBinding, u32>) -> bool = false;
        host => crate::api_frameworks::input_bindings_set;
    ui_accessible(role: u32, label: Str, focused: bool); host => crate::api_ui::ui_accessible;
    ui_world_canvas_depth_test(entity: AckeeEntity, depth_test: bool) -> bool = false; host =>
        crate::api_ui::ui_world_canvas_depth_test;
    crowd_bands_set(entity: AckeeEntity, bands: In<AckeeCrowdBands>) -> bool = false; host =>
        crate::api_render_extras::crowd_bands_set;
    crowd_bands_get(entity: AckeeEntity, out: OptOut<AckeeCrowdBands>) -> bool = false;
        host => crate::api_render_extras::crowd_bands_get;
    impostor_set(entity: AckeeEntity, raw: In<AckeeImpostor>) -> bool = false; host =>
        crate::api_render_extras::impostor_set;
    impostor_clear(entity: AckeeEntity) -> bool = false; host =>
        crate::api_render_extras::impostor_clear;
    particle_count(entity: AckeeEntity) -> u32 = 0; host =>
        crate::api_render_extras::particle_count;
    particle_state_hash(entity: AckeeEntity) -> u64 = 0; host =>
        crate::api_render_extras::particle_state_hash;
    dlc_owned(app_id: u32) -> bool = false; host => crate::api_storefront::dlc_owned;
    store_open(app_id: u32, add_to_cart: bool) -> bool = false; host =>
        crate::api_storefront::store_open;
    dlc_take_installed() -> u32 = 0; host => crate::api_storefront::dlc_take_installed;
    body2d_velocity(entity: AckeeEntity, out: OptOut<AckeeVec3>) -> bool = false;
        host => crate::api_two_d::body2d_velocity;
    body2d_set_velocity(entity: AckeeEntity, v: In<AckeeVec3>) -> bool = false;
        own(entity) => crate::api_two_d::body2d_set_velocity;
    body2d_impulse(entity: AckeeEntity, x: f32, y: f32) -> bool = false;
        own(entity) => crate::api_two_d::body2d_impulse;
    raycast_2d(origin_x: f32, origin_y: f32, direction_x: f32, direction_y: f32, max_distance: f32, exclude: AckeeEntity, out: OptOut<AckeeRayHit>) -> bool = false;
        host => crate::api_two_d::raycast_2d;
    character2d_move(entity: AckeeEntity, x: f32, y: f32) -> u32 = 0;
        own(entity) => crate::api_two_d::character2d_move;
    tile_get(entity: AckeeEntity, layer: Str, x: i32, y: i32) -> u32 = ACKEE_NO_TILE; host =>
        crate::api_two_d::tile_get;
    tile_set(entity: AckeeEntity, layer: Str, x: i32, y: i32, tile: u32) -> bool = false; host =>
        crate::api_two_d::tile_set;
    tile_paint_terrain(entity: AckeeEntity, layer: Str, terrain: Str, x: i32, y: i32) -> bool = false;
        host => crate::api_two_d::tile_paint_terrain;
    skeleton2d_play(entity: AckeeEntity, clip: Str) -> bool = false;
        own(entity) => crate::api_two_d::skeleton2d_play;
    light2d_set(entity: AckeeEntity, c: In<AckeeVec3>, intensity: f32, radius: f32) -> bool = false;
        own(entity) => crate::api_two_d::light2d_set;
    skeleton2d_event_count(entity: AckeeEntity) -> u32 = 0;
        own(entity) => crate::api_two_d::skeleton2d_event_count;
    skeleton2d_event(entity: AckeeEntity, index: u32, name: TextOut<u32>, kind: OptOut<i32>) -> i32 = -1;
        own(entity) => crate::api_two_d::skeleton2d_event;
    light2d_set_shape(entity: AckeeEntity, height: f32, softness: f32, penetration: f32) -> bool = false;
        own(entity) => crate::api_two_d::light2d_set_shape;
    weather_deep_snow_resistance(position: AckeeVec3) -> f32 = 0.0;
        parallel => crate::api_weather_map::weather_deep_snow_resistance;
    weather_deep_snow_depth(position: AckeeVec3) -> f32 = 0.0;
        parallel => crate::api_weather_map::weather_deep_snow_depth;
    weather_mud(position: AckeeVec3) -> f32 = 0.0; parallel => crate::api_weather_map::weather_mud;
    weather_for(entity: AckeeEntity, out: OptOut<AckeeWeatherSample>) -> bool = false;
        parallel => crate::api_weather_map::weather_for;
    data_layer_set(name: AbiStr, on: bool) -> bool = false; host => crate::api_far_field::data_layer_set;
    data_layer_get(name: AbiStr) -> i32 = -1; parallel => crate::api_far_field::data_layer_get;
    grid_cell_state(layer: AbiStr, position: AckeeVec3) -> i32 = ACKEE_GRID_CELL_NONE;
        parallel => crate::api_far_field::grid_cell_state;
    grid_ready_at(position: AckeeVec3) -> bool = false;
        parallel => crate::api_far_field::grid_ready_at;
    grid_hold_clock() -> bool = false; parallel => crate::api_far_field::grid_hold_clock;
    material_entity_parameter_set(entity: AckeeEntity, name: Str, value: ArrayIn<f32, 4>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_render_extras::material_entity_parameter_set;
    material_entity_parameter_get(entity: AckeeEntity, name: Str, value: ArrayOut<f32, 4>) -> AckeeStatus = ACKEE_ERROR;
        parallel => crate::api_render_extras::material_entity_parameter_get;
    material_entity_parameters_clear(entity: AckeeEntity) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_render_extras::material_entity_parameters_clear;
    fx_channel_write(channel: AbiStr, event: SizedIn<AckeeChannelEvent>) -> bool = false;
        host => crate::api_render_extras::fx_channel_write;
    fx_channel_stats(channel: AbiStr, out: OptArrayOut<u64, 5>) -> bool = false;
        parallel => crate::api_render_extras::fx_channel_stats;
    input_composition(out: TextOut, caret: OptOut<u32>) -> u32 = 0;
        parallel => crate::api_text::input_composition;
    input_ime_area(rect: OptIn<AckeeRect>); host => crate::api_text::input_ime_area;
    clipboard_get(out: TextOut) -> usize = 0; host => crate::api_text::clipboard_get;
    clipboard_set(text: Str); host => crate::api_text::clipboard_set;
    ui_text_styled(font: u32, x: f32, y: f32, size: f32, max_width: f32, tint_: OptIn<AckeeColor>, align: u32, value: Str, style: SizedIn<AckeeTextStyle>);
        host => crate::api_text::ui_text_styled;
    locale_set(locale: Str) -> bool = false; host => crate::api_text::locale_set;
    leaderboard_request(board: Str, range: i32, first_or_before: i32, last_or_after: i32) -> bool = false;
        host => crate::api_online::leaderboard_request;
    leaderboard_count(board: Str) -> i32 = -1; host => crate::api_online::leaderboard_count;
    leaderboard_entry(board: Str, index: u32, rank: OptOut<u32>, score: OptOut<i64>, name: TextOut, name_length: OptOut<usize>) -> bool = false;
        host => crate::api_online::leaderboard_entry;
    lobby_search(query: InText<AckeeLobbyQuery>) -> i32 = -1; host => crate::api_online::lobby_search;
    lobby_search_result(index: u32, members: OptOut<u32>, max_members: OptOut<u32>) -> u64 = 0;
        host => crate::api_online::lobby_search_result;
    lobby_search_data(index: u32, key: Str, out: TextOut) -> usize = 0;
        host => crate::api_online::lobby_search_data;
    net_refusal(out: TextOut) -> usize = 0; host => crate::api_online::net_refusal;
    cvar_register(name: AbiStr, default_value: AbiStr, help: AbiStr, choices: AbiStr, desc: SizedIn<AckeeCvarDesc>) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_instruments::cvar_register;
    cvar_get_bool(name: AbiStr) -> bool = false; parallel => crate::api_instruments::cvar_get_bool;
    cvar_get_number(name: AbiStr) -> f64 = f64::NAN; parallel => crate::api_instruments::cvar_get_number;
    cvar_get_text(name: AbiStr, out: TextOut) -> usize = 0; parallel => crate::api_instruments::cvar_get_text;
    cvar_set(name: AbiStr, value: AbiStr) -> AckeeStatus = ACKEE_ERROR; host => crate::api_instruments::cvar_set;
    cvar_generation() -> u64 = 0; parallel => crate::api_instruments::cvar_generation;
    console_command_register(name: AbiStr, usage: AbiStr, help: AbiStr, flags: u32) -> AckeeStatus = ACKEE_ERROR;
        host => crate::api_instruments::console_command_register;
    console_command_next(name: AbiStr, args_out: TextOut) -> i64 = -1;
        host => crate::api_instruments::console_command_next;
    console_print(line: AbiStr); host => crate::api_instruments::console_print;
    net_set_groups(entity: AckeeEntity, groups: u64) -> bool = false; host => crate::api_servers::net_set_groups;
    net_groups(entity: AckeeEntity) -> u64 = 0; parallel => crate::api_servers::net_groups;
    net_set_client_groups(client: u32, groups: u64) -> bool = false;
        host => crate::api_servers::net_set_client_groups;
    net_set_dormant(entity: AckeeEntity, dormant: bool) -> bool = false;
        host => crate::api_servers::net_set_dormant;
    net_flush_dormancy(entity: AckeeEntity) -> bool = false; host => crate::api_servers::net_flush_dormancy;
    net_set_spectator(client: u32, on: bool) -> bool = false; host => crate::api_servers::net_set_spectator;
    net_record_start(keyframe_ticks: u32, window_ticks: u32) -> bool = false;
        host => crate::api_servers::net_record_start;
    net_record_save(path: Str) -> bool = false; host => crate::api_servers::net_record_save;
    net_replay_start(path: Str) -> bool = false; host => crate::api_servers::net_replay_start;
    net_replay_seek(tick: u64) -> bool = false; host => crate::api_servers::net_replay_seek;
    net_replay_set_speed(speed: f32); host => crate::api_servers::net_replay_set_speed;
    net_replay_stop(); host => crate::api_servers::net_replay_stop;
    net_replay_state(out: OptOut<AckeeReplayState>) -> bool = false;
        parallel => crate::api_servers::net_replay_state;
    net_anti_cheat_violation(out: TextOut) -> usize = 0;
        parallel => crate::api_servers::net_anti_cheat_violation;
    state_machine_start(entity: AckeeEntity, path: Str) -> bool = false;
        host => crate::api_game_rules::state_machine_start;
    state_machine_send(entity: AckeeEntity, event: Str) -> bool = false;
        own(entity) => crate::api_game_rules::state_machine_send;
    state_machine_state(entity: AckeeEntity, out: TextOut) -> usize = 0;
        own(entity) => crate::api_game_rules::state_machine_state;
    ability_grant(entity: AckeeEntity, path: Str) -> bool = false; host => crate::api_game_rules::ability_grant;
    ability_revoke(entity: AckeeEntity, path: Str) -> bool = false;
        own(entity) => crate::api_game_rules::ability_revoke;
    ability_activate(entity: AckeeEntity, path: Str, predicted: bool, out_id: OptOut<u64>) -> i32 = ACKEE_ABILITY_REFUSED;
        host => crate::api_game_rules::ability_activate;
    ability_cancel(entity: AckeeEntity, path: Str) -> bool = false;
        own(entity) => crate::api_game_rules::ability_cancel;
    ability_active(entity: AckeeEntity, path: Str) -> bool = false;
        own(entity) => crate::api_game_rules::ability_active;
    ability_event(entity: AckeeEntity, event: Str) -> bool = false; host => crate::api_game_rules::ability_event;
    ability_finish_task(entity: AckeeEntity, name: Str, succeeded: bool) -> u32 = 0;
        host => crate::api_game_rules::ability_finish_task;
    ability_cue_next(entity: AckeeEntity, out: OptOut<AckeeCue>, text: TextOut) -> i64 = -1;
        host => crate::api_game_rules::ability_cue_next;
    camera_view_target(camera: AckeeEntity, rig: AckeeEntity, seconds: f32, curve: u32) -> bool = false;
        host => crate::api_game_rules::camera_view_target;
    camera_shake(shake: SizedIn<AckeeShake>, scale: f32) -> bool = false; host => crate::api_game_rules::camera_shake;
    camera_modifier_add(modifier: SizedIn<AckeeCameraModifier>) -> u64 = 0;
        host => crate::api_game_rules::camera_modifier_add;
    camera_modifier_remove(id: u64) -> bool = false; host => crate::api_game_rules::camera_modifier_remove;
    camera_rig_turn(rig: AckeeEntity, yaw: f32, pitch: f32) -> bool = false;
        own(rig) => crate::api_game_rules::camera_rig_turn;
    rules_join(name: Str) -> u32 = ACKEE_RULES_NO_PLAYER; host => crate::api_game_rules::rules_join;
    rules_player(player: u32, out: SizedOut<AckeePlayerState>, name: TextOut, team: TextOut) -> bool = false;
        parallel => crate::api_game_rules::rules_player;
    rules_score(player: u32, points: i32) -> bool = false; host => crate::api_game_rules::rules_score;
    rules_killed(victim: u32, by: i64) -> bool = false; host => crate::api_game_rules::rules_killed;
    rules_phase() -> u32 = ACKEE_MATCH_NONE; parallel => crate::api_game_rules::rules_phase;
    pawn_possess(player: u32, pawn: AckeeEntity) -> bool = false; host => crate::api_game_rules::pawn_possess;
    pawn_of(player: u32) -> AckeeEntity = AckeeEntity::default(); parallel => crate::api_game_rules::pawn_of;
    persist_set(name: Str, value: In<AckeePersistValue>, text: Str) -> bool = false;
        host => crate::api_game_rules::persist_set;
    persist_get(name: Str, out: OptOut<AckeePersistValue>, text: TextOut) -> i64 = -1;
        parallel => crate::api_game_rules::persist_get;
    record_save(schema: Str, slot: Str, fields: Slice<AckeeRecordField, u32>, text: Str) -> bool = false;
        host => crate::api_game_rules::record_save;
    record_load(schema: Str, slot: Str, out: SliceOut<AckeeRecordField, u32>, text: TextOut, text_length: OptOut<usize>, written_at: OptOut<u32>) -> i32 = -1;
        host => crate::api_game_rules::record_load;
    audio_control_set(name: AbiStr, value: f32) -> bool = false; host => crate::api_mix_desk::audio_control_set;
    audio_control_gate(name: AbiStr, on: bool) -> bool = false; host => crate::api_mix_desk::audio_control_gate;
    audio_control_get(name: AbiStr) -> f32 = f32::NAN; parallel => crate::api_mix_desk::audio_control_get;
    sound_play_quantized(bus: u32, path: AbiStr, volume: f32, quantize: u32) -> u32 = 0;
        host => crate::api_mix_desk::sound_play_quantized;
    sound_shape_set(sound: u32, shape: SizedIn<AckeeSoundShape>) -> bool = false;
        host => crate::api_mix_desk::sound_shape_set;
    audio_curve_find(name: AbiStr) -> i32 = -1; free => crate::api_mix_desk::audio_curve_find;
    audio_hrtf_set(on: bool); host => crate::api_mix_desk::audio_hrtf_set;
    audio_hrtf_get() -> bool = false; parallel => crate::api_mix_desk::audio_hrtf_get;
    audio_middleware_post(event: AbiStr, entity: AckeeEntity) -> u32 = 0;
        host => crate::api_mix_desk::audio_middleware_post;
    audio_middleware_stop(playing: u32, fade: f32); host => crate::api_mix_desk::audio_middleware_stop;
    audio_middleware_parameter(name: AbiStr, value: f32, entity: AckeeEntity);
        host => crate::api_mix_desk::audio_middleware_parameter;
    spline_sample(entity: AckeeEntity, distance: f32, out: OptOut<AckeeSplineFrame>) -> bool = false;
        parallel => crate::api_splines::spline_sample;
    spline_length(entity: AckeeEntity) -> f32 = -1.0; parallel => crate::api_splines::spline_length;
    spline_nearest(entity: AckeeEntity, point: AckeeVec3) -> f32 = -1.0;
        parallel => crate::api_splines::spline_nearest;
    animation_curve(entity: AckeeEntity, name: Str, out: OptOut<f32>) -> bool = false;
        parallel => crate::api_animators::animation_curve;
    animation_notify_active(entity: AckeeEntity, state: Str) -> bool = false;
        parallel => crate::api_animators::animation_notify_active;
    animation_link_layer(entity: AckeeEntity, layer: Str) -> AckeeStatus = ACKEE_ERROR;
        own(entity) => crate::api_animators::animation_link_layer;
    animation_unlink_layer(entity: AckeeEntity, layer: Str) -> AckeeStatus = ACKEE_ERROR;
        own(entity) => crate::api_animators::animation_unlink_layer;
    animation_warp_target(entity: AckeeEntity, name: Str, position: AckeeVec3, seconds: f32) -> AckeeStatus = ACKEE_ERROR;
        own(entity) => crate::api_animators::animation_warp_target;
    animation_clear_warp(entity: AckeeEntity, name: Str) -> AckeeStatus = ACKEE_ERROR;
        own(entity) => crate::api_animators::animation_clear_warp;
    animation_match_state(entity: AckeeEntity, out: OptOut<AckeeMatchState>, clip: TextOut) -> bool = false;
        own(entity) => crate::api_animators::animation_match_state;
    animation_has_clip(entity: AckeeEntity, clip: AbiStr) -> bool = false;
        parallel => crate::api_animators::animation_has_clip;
    procedural_cells(volume: AckeeEntity, out: SliceOut<AckeeProceduralCell, u32>) -> u32 = 0;
        parallel => crate::api_procedural::procedural_cells;
    procedural_request_cells(volume: AckeeEntity, cells: Slice<AckeeCellXZ, u32>) -> bool = false;
        host => crate::api_procedural::procedural_request_cells;
    procedural_follow_sources(volume: AckeeEntity) -> bool = false;
        host => crate::api_procedural::procedural_follow_sources;
    procedural_instances_near(volume: AckeeEntity, center: AckeeVec3, radius: f32, out: SliceOut<AckeeEntity, u32>) -> u32 = 0;
        parallel => crate::api_procedural::procedural_instances_near;
    procedural_point_key(entity: AckeeEntity) -> u64 = 0; parallel => crate::api_procedural::procedural_point_key;
    procedural_remove(volume: AckeeEntity, key: u64) -> bool = false;
        host => crate::api_procedural::procedural_remove;
    prefab_spawn_with(path: Str, transform: OptIn<AckeeTransform>, fields: StrPairs<u32>, values: Values<u32>) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_spawn_with::prefab_spawn_with;
    sequence_pause(handle: u32, paused: bool) -> bool = false; host => crate::api_cinematics::sequence_pause;
    sequence_seek(handle: u32, seconds: f32) -> bool = false; host => crate::api_cinematics::sequence_seek;
    sequence_bind(handle: u32, path: AbiStr, entity: AckeeEntity) -> bool = false;
        host => crate::api_cinematics::sequence_bind;
    sequence_play_shot(path: AbiStr, shot: AbiStr) -> u32 = 0; host => crate::api_cinematics::sequence_play_shot;
    sequence_fade() -> f32 = 0.0; parallel => crate::api_cinematics::sequence_fade;
    cine_camera_set(camera: AckeeEntity, control: u32, value: f32) -> bool = false;
        own(camera) => crate::api_cinematics::cine_camera_set;
    cine_camera_get(camera: AckeeEntity, control: u32) -> f32 = f32::NAN;
        parallel => crate::api_cinematics::cine_camera_get;
    cine_camera_look_at(camera: AckeeEntity, target: AbiStr, lag: f32) -> bool = false;
        own(camera) => crate::api_cinematics::cine_camera_look_at;
    cine_camera_focus_on(camera: AckeeEntity, target: AbiStr, offset: f32, lag: f32) -> bool = false;
        own(camera) => crate::api_cinematics::cine_camera_focus_on;
    take_record_start(targets: StrSlice<usize>) -> bool = false; host => crate::api_cinematics::take_record_start;
    take_record_stop(path: AbiStr) -> bool = false; host => crate::api_cinematics::take_record_stop;
    asset_read_text(path: Str, out: TextOut) -> usize = ACKEE_ASSET_MISSING;
        host => crate::api_ui_designer::asset_read_text;
    asset_generation(path: Str) -> u64 = 0; host => crate::api_ui_designer::asset_generation;
    ui_layout_open(path: Str) -> u32 = 0; host => crate::api_ui_designer::ui_layout_open;
    ui_layout_close(ui: u32) -> bool = false; host => crate::api_ui_designer::ui_layout_close;
    ui_layout_set_number(ui: u32, name: AbiStr, value: f64) -> bool = false;
        host => crate::api_ui_designer::ui_layout_set_number;
    ui_layout_set_text(ui: u32, name: AbiStr, value: AbiStr) -> bool = false;
        host => crate::api_ui_designer::ui_layout_set_text;
    ui_layout_set_bool(ui: u32, name: AbiStr, value: bool) -> bool = false;
        host => crate::api_ui_designer::ui_layout_set_bool;
    ui_layout_get_number(ui: u32, name: AbiStr) -> f64 = f64::NAN;
        host => crate::api_ui_designer::ui_layout_get_number;
    ui_layout_get_text(ui: u32, name: AbiStr, out: TextOut) -> usize = 0;
        host => crate::api_ui_designer::ui_layout_get_text;
    ui_layout_set_theme(ui: u32, theme: AbiStr) -> bool = false;
        host => crate::api_ui_designer::ui_layout_set_theme;
    ui_layout_play(ui: u32, animation: AbiStr) -> bool = false;
        host => crate::api_ui_designer::ui_layout_play;
    ui_layout_go_to(ui: u32, state: AbiStr) -> bool = false;
        host => crate::api_ui_designer::ui_layout_go_to;
    ui_layout_draw(ui: u32) -> bool = false; host => crate::api_ui_designer::ui_layout_draw;
    ui_layout_fired(ui: u32, id: AbiStr) -> bool = false;
        host => crate::api_ui_designer::ui_layout_fired;
    ui_screen_push(ui: u32, name: AbiStr) -> bool = false;
        host => crate::api_ui_designer::ui_screen_push;
    ui_screen_pop() -> bool = false; host => crate::api_ui_designer::ui_screen_pop;
    ui_screen_top(out: TextOut) -> usize = 0; host => crate::api_ui_designer::ui_screen_top;
    ui_screens_draw() -> bool = false; host => crate::api_ui_designer::ui_screens_draw;
    low_latency_technology() -> u32 = ACKEE_LATENCY_TECH_NONE;
        host => crate::api_latency::low_latency_technology;
    low_latency_reason(out: TextOut) -> usize = 0; host => crate::api_latency::low_latency_reason;
    low_latency_set(mode: u32) -> bool = false; host => crate::api_latency::low_latency_set;
    low_latency_get() -> u32 = ACKEE_LOW_LATENCY_OFF; host => crate::api_latency::low_latency_get;
    latency_report(out: SizedOut<AckeeLatencyReport>) -> bool = false;
        host => crate::api_latency::latency_report;
    system_query_next(); manual => crate::api_data::system_query_next;
    system_mark_changed(); manual => crate::api_data::system_mark_changed;
    system_resource(); manual => crate::api_data::system_resource;
    data_handle(); manual => crate::api_data::data_handle;
    resource_handle(); manual => crate::api_data::resource_handle;
    data_get(); manual => crate::api_data::data_get;
    resource_get(); manual => crate::api_data::resource_get;
    command_spawn(); manual => crate::api_data::command_spawn;
    command_insert(); manual => crate::api_data::command_insert;
    command_remove(); manual => crate::api_data::command_remove;
    command_despawn(); manual => crate::api_data::command_despawn;
    pad_steam_input(pad: u32) -> bool = false; parallel => crate::api_players::pad_steam_input;
    nav_link(link: AckeeEntity, out: OptOut<AckeeNavLink>) -> bool = false; parallel =>
        crate::api_nav::nav_link;
    clock_now(out: OptOut<AckeeClock>) -> bool = false; parallel => crate::api_time::clock_now;
    mesh_create(positions: StrictSlice<AckeeVec3, u32>, normals: StrictSlice<AckeeVec3, u32>, uvs: StrictSlice<AckeeVec2, u32>, colors: StrictSlice<AckeeColor, u32>, indices: StrictSlice<u32, u32>, submeshes: StrictSlice<AckeeSubmesh, u32>) -> u32 = 0;
        host => crate::api_meshes::mesh_create;
    mesh_update(mesh: u32, positions: StrictSlice<AckeeVec3, u32>, normals: StrictSlice<AckeeVec3, u32>, uvs: StrictSlice<AckeeVec2, u32>, colors: StrictSlice<AckeeColor, u32>, indices: StrictSlice<u32, u32>, submeshes: StrictSlice<AckeeSubmesh, u32>) -> bool = false;
        host => crate::api_meshes::mesh_update;
    mesh_destroy(mesh: u32) -> bool = false; host => crate::api_meshes::mesh_destroy;
    material_create(desc: SizedIn<AckeeMaterialDesc>, texture: OptStr) -> u32 = 0;
        host => crate::api_meshes::material_create;
    material_load(path: Str) -> u32 = 0; host => crate::api_meshes::material_load;
    material_destroy(material: u32) -> bool = false; host => crate::api_meshes::material_destroy;
    mesh_spawn(mesh: u32, materials: StrictSlice<u32, u32>, transform: OptIn<AckeeTransform>, flags: u32) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_meshes::mesh_spawn;
    mesh_set_of(entity: AckeeEntity, mesh: u32, materials: StrictSlice<u32, u32>, flags: u32) -> bool = false;
        host => crate::api_meshes::mesh_set_of;
    terrain_sculpt(desc: SizedIn<AckeeTerrainSculpt>) -> bool = false;
        host => crate::api_terraform::terrain_sculpt;
    terrain_flatten_path(points: StrictSlice<AckeeVec3, u32>, width: f32, falloff: f32, flags: u32) -> bool = false;
        host => crate::api_terraform::terrain_flatten_path;
    terrain_paint(layer: Str, center: AckeeVec3, radius: f32, hardness: f32, amount: f32) -> bool = false;
        host => crate::api_terraform::terrain_paint;
    rule_count() -> u32 = 0; host => crate::api_rules::rule_count;
    rule_name(index: u32, out: TextOut) -> usize = 0; host => crate::api_rules::rule_name;
    rule_state(name: Str) -> i32 = ACKEE_RULE_UNKNOWN; host => crate::api_rules::rule_state;
    rule_stage(name: Str) -> i32 = ACKEE_RULE_UNKNOWN; host => crate::api_rules::rule_stage;
    rule_set_enabled(name: Str, enabled: bool) -> bool = false;
        host => crate::api_rules::rule_set_enabled;
    engine_component_count() -> u32 = 0; host => crate::api_components::engine_component_count;
    engine_component_name(index: u32, out: TextOut) -> usize = 0;
        host => crate::api_components::engine_component_name;
    component_schema(name: Str, out: OptOut<AckeeComponentSchema>) -> bool = false;
        host => crate::api_components::component_schema;
    component_field(name: Str, index: u32, out: OptOut<AckeeComponentField>, field_name: TextOut) -> usize = 0;
        host => crate::api_components::component_field;
    event_send(entity: AckeeEntity, event: Str, data: StrictSlice<u8, u32>) -> bool = false;
        parallel => crate::api_events::event_send;
    system_event_count() -> u32 = 0; parallel => crate::api_events::system_event_count;
    system_event(index: u32, out: OptOut<AckeeSystemEvent>) -> bool = false;
        parallel => crate::api_events::system_event;
    system_delta() -> f32 = 0.0; parallel => crate::api_events::system_delta;
    terrain_cut_holes(center: AckeeVec3, radius: f32) -> bool = false;
        host => crate::api_terraform::terrain_cut_holes;
    terrain_fill_holes(center: AckeeVec3, radius: f32) -> bool = false;
        host => crate::api_terraform::terrain_fill_holes;
    terrain_is_hole_at(x: f32, z: f32) -> bool = false;
        host => crate::api_terrain::terrain_is_hole_at;
    terrain_tunnel_create(points: StrictSlice<AckeeVec3, u32>, radius: f32, materials: StrictSlice<u32, u32>, flags: u32) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_tunnels::terrain_tunnel_create;
    terrain_tunnel_remove(tunnel: AckeeEntity) -> bool = false;
        host => crate::api_tunnels::terrain_tunnel_remove;
    terrain_set_xray(amount: f32) -> bool = false;
        host => crate::api_terraform::terrain_set_xray;
    water_fill(point: AckeeVec3, level: f32, rate: f32) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_water_bodies::water_fill;
    water_set_level(body: AckeeEntity, level: f32, rate: f32) -> bool = false;
        host => crate::api_water_bodies::water_set_level;
    water_level_of(body: AckeeEntity, out: OptOut<f32>) -> bool = false;
        host => crate::api_water_bodies::water_level_of;
    water_set_look(body: AckeeEntity, color: AckeeColor, clarity: f32) -> bool = false;
        host => crate::api_water_bodies::water_set_look;
    water_add_inflow(body: AckeeEntity, point: AckeeVec3, direction: AckeeVec3, strength: f32, width: f32) -> bool = false;
        host => crate::api_water_bodies::water_add_inflow;
    water_clear_inflows(body: AckeeEntity) -> bool = false;
        host => crate::api_water_bodies::water_clear_inflows;
    water_remove(body: AckeeEntity, rate: f32) -> bool = false;
        host => crate::api_water_bodies::water_remove;
    water_body_at(x: f32, z: f32) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_water_bodies::water_body_at;
    water_keep_out(points: StrictSlice<AckeeVec3, u32>, width: f32, on: bool) -> bool = false;
        host => crate::api_water_bodies::water_keep_out;
    road_build(points: StrictSlice<AckeeRoadPoint, u32>, section: StrictSlice<AckeeRoadSectionPoint, u32>, materials: StrictSlice<u32, u32>, desc: SizedIn<AckeeRoadDesc>) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_roads::road_build;
    road_junction_build(roads: StrictSlice<AckeeEntity, u32>, materials: StrictSlice<u32, u32>, surface_slot: u32, line_width: f32, flags: u32) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_roads::road_junction_build;
    terrain_import_heightmap(path: Str, desc: SizedIn<AckeeHeightmapDesc>) -> bool = false;
        host => crate::api_ground::terrain_import_heightmap;
    terrain_buildable(area: SizedIn<AckeeGroundArea>, out: OptOut<AckeeGroundReport>) -> bool = false;
        host => crate::api_ground::terrain_buildable;
    terrain_level_area(area: SizedIn<AckeeGroundArea>, height: f32, falloff: f32, flags: u32) -> bool = false;
        host => crate::api_ground::terrain_level_area;
    overlay_set(name: Str, desc: SizedIn<AckeeOverlayDesc>, values: StrictSlice<f32, u32>, colors: StrictSlice<AckeeColor, u32>) -> bool = false;
        host => crate::api_overlays::overlay_set;
    overlay_show(name: Str, opacity: f32) -> bool = false;
        host => crate::api_overlays::overlay_show;
    overlay_remove(name: Str) -> bool = false;
        host => crate::api_overlays::overlay_remove;
    world_set_bounds(min: AckeeVec3, max: AckeeVec3) -> bool = false;
        host => crate::api_ground::world_set_bounds;
    world_bounds(min: OptOut<AckeeVec3>, max: OptOut<AckeeVec3>) -> bool = false;
        host => crate::api_ground::world_bounds;
    lane_add(points: StrictSlice<AckeeVec3, u32>, desc: SizedIn<AckeeLaneDesc>) -> u32 = 0;
        host => crate::api_traffic::lane_add;
    lanes_from_road(road: AckeeEntity, desc: SizedIn<AckeeRoadLanes>, out: SliceOut<u32, u32>) -> u32 = 0;
        host => crate::api_traffic::lanes_from_road;
    lanes_join(junction: AckeeEntity, speed: f32) -> u32 = 0;
        host => crate::api_traffic::lanes_join;
    lane_connect(from: u32, to: u32, speed: f32, priority: i32) -> u32 = 0;
        host => crate::api_traffic::lane_connect;
    lanes_beside(a: u32, b: u32) -> bool = false;
        host => crate::api_traffic::lanes_beside;
    lane_remove(lane: u32) -> bool = false;
        host => crate::api_traffic::lane_remove;
    lane_set_open(lane: u32, open: bool) -> bool = false;
        host => crate::api_traffic::lane_set_open;
    lane_set_speed(lane: u32, speed: f32) -> bool = false;
        host => crate::api_traffic::lane_set_speed;
    lane_state(lane: u32, distance: f32, out: OptOut<AckeeLaneState>) -> bool = false;
        host => crate::api_traffic::lane_state;
    lane_nearest(position: AckeeVec3, heading: AckeeVec3, reach: f32, kinds: u32, out: OptOut<AckeeLanePlace>) -> bool = false;
        host => crate::api_traffic::lane_nearest;
    route_find(from: AckeeLanePlace, to: AckeeLanePlace, kinds: u32, out: SliceOut<u32, u32>, seconds: OptOut<f32>) -> u32 = 0;
        host => crate::api_traffic::route_find;
    traffic_driver_add(entity: AckeeEntity, place: AckeeLanePlace, desc: SizedIn<AckeeTrafficDriverDesc>) -> bool = false;
        host => crate::api_traffic::traffic_driver_add;
    traffic_driver_remove(entity: AckeeEntity) -> bool = false;
        host => crate::api_traffic::traffic_driver_remove;
    traffic_driver_go(entity: AckeeEntity, place: AckeeLanePlace) -> bool = false;
        host => crate::api_traffic::traffic_driver_go;
    timetable_add(stops: StrictSlice<AckeeTrafficStop, u32>, headway: f32) -> u32 = 0;
        host => crate::api_traffic::timetable_add;
    traffic_driver_keep(entity: AckeeEntity, timetable: u32, first: u32) -> bool = false;
        host => crate::api_traffic::traffic_driver_keep;
    traffic_set_physics(reach: f32) -> bool = false;
        host => crate::api_traffic::traffic_set_physics;
    place_cast(origin: AckeeVec3, direction: AckeeVec3, rules: SizedIn<AckeePlaceRules>, out: OptOut<AckeePlacement>) -> bool = false;
        host => crate::api_building::place_cast;
    snap_points_set(entity: AckeeEntity, points: StrictSlice<AckeeSnapPoint, u32>) -> bool = false;
        host => crate::api_building::snap_points_set;
    curve_sample(points: StrictSlice<AckeeVec3, u32>, spacing: f32, closed: bool, out: SliceOut<AckeeVec3, u32>) -> u32 = 0;
        host => crate::api_building::curve_sample;
    surface_brush(center: AckeeVec3, normal: AckeeVec3, radius: f32, spacing: f32, seed: u32, layers: u32, out: SliceOut<AckeeRayHit, u32>) -> u32 = 0;
        host => crate::api_building::surface_brush;
    gate_set(entity: AckeeEntity, desc: SizedIn<AckeeGateDesc>) -> bool = false;
        host => crate::api_gates::gate_set;
    gate_remove(entity: AckeeEntity) -> bool = false;
        host => crate::api_gates::gate_remove;
    gate_progress(entity: AckeeEntity, group: u32, out: OptOut<AckeeGateProgress>) -> bool = false;
        host => crate::api_gates::gate_progress;
    gate_standings(group: u32, out: SliceOut<AckeeEntity, u32>) -> u32 = 0;
        host => crate::api_gates::gate_standings;
    gate_reset(entity: AckeeEntity, group: u32) -> bool = false;
        host => crate::api_gates::gate_reset;
    content_save(name: Str, details: StrSlice<u32>, data: OptStr, entities: StrictSlice<AckeeEntity, u32>) -> bool = false;
        host => crate::api_content::content_save;
    content_validate(name: Str, rules: Str, out: TextOut) -> i32 = -1;
        host => crate::api_content::content_validate;
    content_use(name: Str, rules: Str) -> bool = false;
        host => crate::api_content::content_use;
    content_release(name: Str) -> bool = false;
        host => crate::api_content::content_release;
    content_delete(name: Str) -> bool = false;
        host => crate::api_content::content_delete;
    content_count() -> u32 = 0;
        host => crate::api_content::content_count;
    content_name(index: u32, out: TextOut) -> usize = 0;
        host => crate::api_content::content_name;
    content_text(name: Str, field: u32, out: TextOut) -> usize = 0;
        host => crate::api_content::content_text;
    workshop_publish(name: Str, item: u64, visibility: u32, note: Str) -> bool = false;
        host => crate::api_content::workshop_publish;
    workshop_status(out: OptOut<AckeeWorkshopStatus>) -> bool = false;
        host => crate::api_content::workshop_status;
    workshop_subscribe(item: u64, on: bool) -> bool = false;
        host => crate::api_content::workshop_subscribe;
    workshop_items(out: SliceOut<AckeeWorkshopItem, u32>) -> u32 = 0;
        host => crate::api_content::workshop_items;
    workshop_open(item: u64) -> bool = false;
        host => crate::api_content::workshop_open;
    road_network_load(file: Str, reach: f32) -> AckeeEntity = AckeeEntity::default();
        host => crate::api_road_networks::road_network_load;
    road_network_roads(network: AckeeEntity, out: SliceOut<AckeeNetworkRoad, u32>) -> u32 = 0;
        host => crate::api_road_networks::road_network_roads;
    road_network_nodes(network: AckeeEntity, out: SliceOut<AckeeNetworkNode, u32>) -> u32 = 0;
        host => crate::api_road_networks::road_network_nodes;
    road_network_line(network: AckeeEntity, road: u32, offset: f32, out: SliceOut<AckeeVec3, u32>) -> u32 = 0;
        host => crate::api_road_networks::road_network_line;
    road_network_lanes(network: AckeeEntity, road: u32, out: SliceOut<u32, u32>) -> u32 = 0;
        host => crate::api_road_networks::road_network_lanes;
    vehicle_set_controls(entity: AckeeEntity, controls: In<AckeeVehicleControls>) -> bool = false;
        host => crate::api_dynamics::vehicle_set_controls;
    vehicle_set_substeps(entity: AckeeEntity, substeps: u32) -> bool = false;
        host => crate::api_dynamics::vehicle_set_substeps;
    vehicle_set_tyre(entity: AckeeEntity, wheel: u32, file: Str) -> bool = false;
        host => crate::api_dynamics::vehicle_set_tyre;
    vehicle_tyre(entity: AckeeEntity, wheel: u32, out: OptOut<AckeeVehicleTyre>) -> bool = false;
        host => crate::api_dynamics::vehicle_tyre;
    vehicle_tyre_set_condition(entity: AckeeEntity, wheel: u32, condition: In<AckeeTyreCondition>) -> bool = false;
        host => crate::api_dynamics::vehicle_tyre_set_condition;
    vehicle_steering_force(entity: AckeeEntity) -> f32 = 0.0;
        host => crate::api_dynamics::vehicle_steering_force;
    vehicle_set_aero_surface(entity: AckeeEntity, surface: u32, degrees: f32) -> bool = false;
        host => crate::api_dynamics::vehicle_set_aero_surface;
    driving_line_set(entity: AckeeEntity, points: StrictSlice<AckeeRoutePoint, u32>, closed: bool, pace: In<AckeeLinePace>) -> bool = false;
        host => crate::api_drivers::driving_line_set;
    driving_line_at(entity: AckeeEntity, distance: f32, out: OptOut<AckeeLinePlace>) -> bool = false;
        host => crate::api_drivers::driving_line_at;
    driving_line_nearest(entity: AckeeEntity, position: AckeeVec3, near: f32, out: OptOut<AckeeLineNearest>) -> bool = false;
        host => crate::api_drivers::driving_line_nearest;
    driver_agent_set(entity: AckeeEntity, line: AckeeEntity, style: In<AckeeDriverStyle>) -> bool = false;
        host => crate::api_drivers::driver_agent_set;
    driver_agent_remove(entity: AckeeEntity) -> bool = false;
        host => crate::api_drivers::driver_agent_remove;
    deformable_set(entity: AckeeEntity, desc: In<AckeeDeformableDesc>) -> bool = false;
        host => crate::api_deform::deformable_set;
    deformable_add_part(entity: AckeeEntity, part: AckeeEntity, desc: In<AckeeDeformPartDesc>) -> bool = false;
        host => crate::api_deform::deformable_add_part;
    deform_dent(entity: AckeeEntity, position: AckeeVec3, push: AckeeVec3, radius: f32) -> bool = false;
        host => crate::api_deform::deform_dent;
    deform_repair(entity: AckeeEntity) -> bool = false;
        host => crate::api_deform::deform_repair;
    deform_part_off(part: AckeeEntity) -> bool = false;
        host => crate::api_deform::deform_part_off;
    assembly_fit(entity: AckeeEntity, place: Str, part: Str) -> u32 = ACKEE_FIT_NO_ENTITY;
        host => crate::api_assembly::assembly_fit;
    assembly_take(entity: AckeeEntity, place: Str) -> bool = false;
        host => crate::api_assembly::assembly_take;
    assembly_place_count(entity: AckeeEntity) -> u32 = 0;
        host => crate::api_assembly::assembly_place_count;
    assembly_place_name(entity: AckeeEntity, index: u32, out: TextOut) -> usize = 0;
        host => crate::api_assembly::assembly_place_name;
    assembly_place(entity: AckeeEntity, place: Str, out: OptOut<AckeeAssemblyPlace>) -> bool = false;
        host => crate::api_assembly::assembly_place;
    assembly_place_text(entity: AckeeEntity, place: Str, field: u32, out: TextOut) -> usize = 0;
        host => crate::api_assembly::assembly_place_text;
    assembly_set_wear(entity: AckeeEntity, place: Str, wear: f32, failed: bool) -> bool = false;
        host => crate::api_assembly::assembly_set_wear;
    assembly_value(entity: AckeeEntity, name: Str, out: OptOut<AckeeAssemblyValue>) -> bool = false;
        host => crate::api_assembly::assembly_value;
    assembly_value_count(entity: AckeeEntity) -> u32 = 0;
        host => crate::api_assembly::assembly_value_count;
    assembly_value_name(entity: AckeeEntity, index: u32, out: TextOut) -> usize = 0;
        host => crate::api_assembly::assembly_value_name;
    assembly_tune(entity: AckeeEntity, name: Str, value: f32) -> bool = false;
        host => crate::api_assembly::assembly_tune;
    assembly_tune_curve(entity: AckeeEntity, name: Str, points: StrictSlice<AckeeVec2, u32>) -> bool = false;
        host => crate::api_assembly::assembly_tune_curve;
    assembly_untune(entity: AckeeEntity, name: Str) -> bool = false;
        host => crate::api_assembly::assembly_untune;
    assembly_validate(entity: AckeeEntity, limits: Str, out: TextOut) -> i32 = -1;
        host => crate::api_assembly::assembly_validate;
    assembly_sample(entity: AckeeEntity, what: Str, input: In<AckeeAssemblyInput>, out: SliceOut<AckeeVec2, u32>) -> u32 = 0;
        host => crate::api_assembly::assembly_sample;
    assembly_export(entity: AckeeEntity, what: u32, out: TextOut) -> usize = 0;
        host => crate::api_assembly::assembly_export;
    assembly_import(entity: AckeeEntity, text: Str) -> bool = false;
        host => crate::api_assembly::assembly_import;
    assembly_load(entity: AckeeEntity, file: Str) -> bool = false;
        host => crate::api_assembly::assembly_load;
    assembly_hash(entity: AckeeEntity) -> u64 = 0;
        host => crate::api_assembly::assembly_hash;
    livery_load(entity: AckeeEntity, file: Str) -> bool = false;
        host => crate::api_livery::livery_load;
    livery_set_paint(entity: AckeeEntity, paint: In<AckeePaint>) -> bool = false;
        host => crate::api_livery::livery_set_paint;
    livery_layer_set(entity: AckeeEntity, index: u32, layer: In<AckeeLiveryLayer>, image: Str) -> bool = false;
        host => crate::api_livery::livery_layer_set;
    livery_layer(entity: AckeeEntity, index: u32, out: OptOut<AckeeLiveryLayer>) -> bool = false;
        host => crate::api_livery::livery_layer;
    livery_layer_image(entity: AckeeEntity, index: u32, out: TextOut) -> usize = 0;
        host => crate::api_livery::livery_layer_image;
    livery_layer_remove(entity: AckeeEntity, index: u32) -> bool = false;
        host => crate::api_livery::livery_layer_remove;
    livery_layer_count(entity: AckeeEntity) -> u32 = 0;
        host => crate::api_livery::livery_layer_count;
    livery_export(entity: AckeeEntity, out: TextOut) -> usize = 0;
        host => crate::api_livery::livery_export;
    livery_import(entity: AckeeEntity, text: Str) -> bool = false;
        host => crate::api_livery::livery_import;
    livery_remove(entity: AckeeEntity) -> bool = false;
        host => crate::api_livery::livery_remove;
}
