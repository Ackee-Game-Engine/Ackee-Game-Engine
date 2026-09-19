//! Runs [OrchestrateLang](https://github.com/Immanuel-Fowler/OrchestrateLang) programs as Ackee
//! Game Engine gameplay components.
//!
//! `ackee build` compiles a project's OrchestrateLang entry file, with [`PRELUDE`] appended,
//! into a library crate named `scripts` (`orchestrate build --lib`). It then builds a module
//! crate that depends on `ackee`, `ackee_orchestrate` and `scripts`, whose `lib.rs` is one line:
//!
//! ```ignore
//! ackee_orchestrate::module!("my_game_orch");
//! ```
//!
//! [`module!`] defines the `Orchestrator` component, which runs the program: started on its
//! entity's first update, ticked every frame and fixed step, and shut down when the entity is
//! despawned. It also implements the prelude's `host engine` functions with the Rust SDK
//! ([`engine`]), so OrchestrateLang code (and the Python landlines it grants them to) can act
//! on the world and call components written in C++, Rust or graphs.
//!
//! One world runs one program per Orchestrate module, and that program owns a single
//! current-thread Tokio runtime, so its workers, event handlers and landline I/O run only
//! inside those callbacks, on the engine's thread. The first Orchestrator to begin play claims
//! it; a second Orchestrator in the same world is refused with a message naming the entity that
//! already has it, and never starts a runtime of its own. Put workers, serverlets and tasks
//! inside the one program rather than an Orchestrator on every entity.

mod context;
pub mod engine;
mod pin;
mod registry;
mod session;

pub use session::{ScriptsHandle, Session, Settings};

/// The OrchestrateLang declarations `ackee build` appends to every entry file: the `Vec3`,
/// `Quat` and `Transform` structs, the `host engine` functions and an empty
/// `on message(name, payload)` handler.
pub const PRELUDE: &str = include_str!("prelude.orch");

#[doc(hidden)]
pub mod __private {
    pub use ::tokio;
}

/// Defines the `Orchestrator` component for the generated `scripts` crate and exports the
/// module. Use it once, at the root of a module crate that depends on `ackee` and `scripts`.
#[macro_export]
macro_rules! module {
    // `ackee build` writes the second form; `io_driver = true` forces Tokio's IO driver on.
    // Either way the generated crate's own answer (`NEEDS_IO_DRIVER`, true when a landline or
    // a secret serverlet starts a child process) turns it on when the program needs it.
    ($name:literal) => {
        $crate::module!($name, io_driver = false);
    };
    ($name:literal, io_driver = $io_driver:literal) => {
        /// The prelude's `host engine` functions, implemented with the Rust SDK.
        #[derive(Debug)]
        struct EngineHost;

        impl ::scripts::Host for EngineHost {
            fn log(&self, level: ::scripts::LogLevel, message: &str) {
                let level = match level {
                    ::scripts::LogLevel::Info => ::ackee::LogLevel::Info,
                    ::scripts::LogLevel::Warning => ::ackee::LogLevel::Warn,
                    ::scripts::LogLevel::Error => ::ackee::LogLevel::Error,
                };
                ::ackee::log(level, message);
            }
            fn engine_self_entity(&self) -> Result<i64, String> {
                Ok($crate::engine::self_entity())
            }
            fn engine_find_entity(&self, name: String) -> Result<i64, String> {
                Ok($crate::engine::find_entity(&name))
            }
            fn engine_entity_name(&self, entity: i64) -> Result<String, String> {
                Ok($crate::engine::entity_name(entity))
            }
            fn engine_is_alive(&self, entity: i64) -> Result<bool, String> {
                Ok($crate::engine::is_alive(entity))
            }
            fn engine_despawn(&self, entity: i64) -> Result<bool, String> {
                Ok($crate::engine::despawn(entity))
            }
            fn engine_spawn_prefab(
                &self,
                path: String,
                position: ::scripts::Vec3,
            ) -> Result<i64, String> {
                Ok($crate::engine::spawn_prefab(
                    &path,
                    [position.x, position.y, position.z],
                ))
            }
            fn engine_position(&self, entity: i64) -> Result<::scripts::Vec3, String> {
                let [x, y, z] = $crate::engine::position(entity);
                Ok(::scripts::Vec3 { x, y, z })
            }
            fn engine_set_position(
                &self,
                entity: i64,
                position: ::scripts::Vec3,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_position(
                    entity,
                    [position.x, position.y, position.z],
                ))
            }
            fn engine_rotation(&self, entity: i64) -> Result<::scripts::Vec3, String> {
                let [x, y, z] = $crate::engine::rotation(entity);
                Ok(::scripts::Vec3 { x, y, z })
            }
            fn engine_set_rotation(
                &self,
                entity: i64,
                rotation: ::scripts::Vec3,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_rotation(
                    entity,
                    [rotation.x, rotation.y, rotation.z],
                ))
            }
            fn engine_rotate_x(&self, entity: i64, radians: f64) -> Result<bool, String> {
                Ok($crate::engine::rotate_x(entity, radians))
            }
            fn engine_rotate_y(&self, entity: i64, radians: f64) -> Result<bool, String> {
                Ok($crate::engine::rotate_y(entity, radians))
            }
            fn engine_rotate_z(&self, entity: i64, radians: f64) -> Result<bool, String> {
                Ok($crate::engine::rotate_z(entity, radians))
            }
            fn engine_scale(&self, entity: i64) -> Result<::scripts::Vec3, String> {
                let [x, y, z] = $crate::engine::scale(entity);
                Ok(::scripts::Vec3 { x, y, z })
            }
            fn engine_set_scale(
                &self,
                entity: i64,
                scale: ::scripts::Vec3,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_scale(
                    entity,
                    [scale.x, scale.y, scale.z],
                ))
            }
            fn engine_transform(&self, entity: i64) -> Result<::scripts::Transform, String> {
                let t = $crate::engine::transform(entity);
                Ok(::scripts::Transform {
                    position: __vec3(t.position),
                    rotation: __quat(t.rotation),
                    scale: __vec3(t.scale),
                })
            }
            fn engine_set_transform(
                &self,
                entity: i64,
                transform: ::scripts::Transform,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_transform(
                    entity,
                    $crate::engine::TransformValue {
                        position: __array3(transform.position),
                        rotation: __array4(transform.rotation),
                        scale: __array3(transform.scale),
                    },
                ))
            }
            fn engine_turn_x(
                &self,
                rotation: ::scripts::Quat,
                radians: f64,
            ) -> Result<::scripts::Quat, String> {
                Ok(__quat($crate::engine::turn_x(__array4(rotation), radians)))
            }
            fn engine_turn_y(
                &self,
                rotation: ::scripts::Quat,
                radians: f64,
            ) -> Result<::scripts::Quat, String> {
                Ok(__quat($crate::engine::turn_y(__array4(rotation), radians)))
            }
            fn engine_turn_z(
                &self,
                rotation: ::scripts::Quat,
                radians: f64,
            ) -> Result<::scripts::Quat, String> {
                Ok(__quat($crate::engine::turn_z(__array4(rotation), radians)))
            }
            fn engine_call(
                &self,
                entity: i64,
                component: String,
                function: String,
            ) -> Result<bool, String> {
                Ok($crate::engine::call(entity, &component, &function))
            }
            fn engine_call_float(
                &self,
                entity: i64,
                component: String,
                function: String,
                argument: f64,
            ) -> Result<f64, String> {
                Ok($crate::engine::call_float(
                    entity, &component, &function, argument,
                ))
            }
            fn engine_get_float(
                &self,
                entity: i64,
                component: String,
                field: String,
            ) -> Result<f64, String> {
                Ok($crate::engine::get_float(entity, &component, &field))
            }
            fn engine_set_float(
                &self,
                entity: i64,
                component: String,
                field: String,
                value: f64,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_float(entity, &component, &field, value))
            }
            fn engine_get_int(
                &self,
                entity: i64,
                component: String,
                field: String,
            ) -> Result<i64, String> {
                Ok($crate::engine::get_int(entity, &component, &field))
            }
            fn engine_set_int(
                &self,
                entity: i64,
                component: String,
                field: String,
                value: i64,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_int(entity, &component, &field, value))
            }
            fn engine_get_bool(
                &self,
                entity: i64,
                component: String,
                field: String,
            ) -> Result<bool, String> {
                Ok($crate::engine::get_bool(entity, &component, &field))
            }
            fn engine_set_bool(
                &self,
                entity: i64,
                component: String,
                field: String,
                value: bool,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_bool(entity, &component, &field, value))
            }
            fn engine_get_text(
                &self,
                entity: i64,
                component: String,
                field: String,
            ) -> Result<String, String> {
                Ok($crate::engine::get_text(entity, &component, &field))
            }
            fn engine_set_text(
                &self,
                entity: i64,
                component: String,
                field: String,
                value: String,
            ) -> Result<bool, String> {
                Ok($crate::engine::set_text(entity, &component, &field, &value))
            }
            fn engine_action_pressed(&self, action: String) -> Result<bool, String> {
                Ok($crate::engine::action_pressed(&action))
            }
            fn engine_action_down(&self, action: String) -> Result<bool, String> {
                Ok($crate::engine::action_down(&action))
            }
            fn engine_axis(&self, name: String) -> Result<f64, String> {
                Ok($crate::engine::axis(&name))
            }
            fn engine_play_sound(&self, path: String, volume: f64) -> Result<(), String> {
                $crate::engine::play_sound(&path, volume);
                Ok(())
            }
            fn engine_set_status(&self, text: String) -> Result<(), String> {
                $crate::engine::set_status(&text);
                Ok(())
            }
            fn engine_global(&self, name: String) -> Result<f64, String> {
                Ok($crate::engine::global(&name))
            }
            fn engine_set_global(&self, name: String, value: f64) -> Result<(), String> {
                $crate::engine::set_global(&name, value);
                Ok(())
            }
            fn engine_elapsed(&self) -> Result<f64, String> {
                Ok($crate::engine::elapsed())
            }
            fn engine_broadcast(&self, name: String, payload: String) -> Result<(), String> {
                $crate::engine::broadcast(&name, &payload);
                Ok(())
            }
            fn engine_is_server(&self) -> Result<bool, String> {
                Ok($crate::engine::is_server())
            }
            fn engine_has_authority(&self, entity: i64) -> Result<bool, String> {
                Ok($crate::engine::has_authority(entity))
            }
        }

        // The prelude's structs and the SDK's arrays, both ways.
        fn __vec3([x, y, z]: [f64; 3]) -> ::scripts::Vec3 {
            ::scripts::Vec3 { x, y, z }
        }
        fn __quat([x, y, z, w]: [f64; 4]) -> ::scripts::Quat {
            ::scripts::Quat { x, y, z, w }
        }
        fn __array3(v: ::scripts::Vec3) -> [f64; 3] {
            [v.x, v.y, v.z]
        }
        fn __array4(q: ::scripts::Quat) -> [f64; 4] {
            [q.x, q.y, q.z, q.w]
        }

        /// The generated program behind [`$crate::Session`].
        struct Program(::scripts::Scripts);

        impl ::core::fmt::Debug for Program {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str("Program")
            }
        }

        impl $crate::ScriptsHandle for Program {
            fn start(
                runtime: &$crate::__private::tokio::runtime::Runtime,
                settings: &$crate::Settings,
            ) -> Result<Self, String> {
                let options = ::scripts::StartOptions {
                    deterministic: settings.deterministic,
                    python: settings.python.clone(),
                    shutdown_grace: settings.shutdown_grace,
                };
                ::scripts::start_with_options(runtime.handle(), EngineHost, options).map(Program)
            }
            fn ready(
                &mut self,
                runtime: &$crate::__private::tokio::runtime::Runtime,
            ) -> Result<(), String> {
                self.0.ready_blocking(runtime)
            }
            fn tick(
                &mut self,
                runtime: &$crate::__private::tokio::runtime::Runtime,
                dt: f64,
            ) -> Result<(), String> {
                self.0.tick_sync(runtime, dt)
            }
            fn fixed_tick(
                &mut self,
                runtime: &$crate::__private::tokio::runtime::Runtime,
                step: f64,
            ) -> Result<(), String> {
                self.0.fixed_tick_sync(runtime, step)
            }
            fn stop_requested(&self) -> bool {
                self.0.stop_requested()
            }
            fn send(&self, name: &str, payload: &str) -> Result<(), String> {
                self.0.trigger_message(name.to_owned(), payload.to_owned())
            }
            fn shutdown(
                self,
                runtime: &$crate::__private::tokio::runtime::Runtime,
            ) -> Result<(), String> {
                self.0.shutdown_blocking(runtime)
            }
        }

        /// Runs this module's OrchestrateLang program: started on the entity's first update,
        /// ticked every frame and fixed step, and shut down when the entity is despawned.
        /// Other components talk to it with `send`; it answers with the `message` event.
        ///
        /// **One per world.** The program this starts -- its runtime, workers, events, tasks
        /// and landlines -- belongs to the world, not to this entity. The first Orchestrator to
        /// begin play owns it; a second one in the same world logs an error naming the entity
        /// that already has it and stays stopped, with `is_running` false. Put gameplay in the
        /// program's own workers and handlers instead of adding an Orchestrator per entity.
        #[derive(::ackee::Component, Debug)]
        #[event(message(name: &str, payload: &str))]
        pub struct Orchestrator {
            /// Runs lifecycle and event hooks on engine time, for replays. Workers,
            /// serverlets and landlines aren't allowed in this mode.
            #[property]
            deterministic: bool,
            /// The Python interpreter for landline serverlets. Empty: `ORCH_PYTHON`, then
            /// `python3`.
            #[property]
            python: ::ackee::AString,
            /// How long stopping the program waits for landline processes, in milliseconds.
            #[property]
            shutdown_grace_ms: i32,
            session: $crate::Session<Program>,
        }

        impl ::core::default::Default for Orchestrator {
            fn default() -> Self {
                Self {
                    deterministic: false,
                    python: ::ackee::AString::default(),
                    shutdown_grace_ms: 0,
                    session: ::core::default::Default::default(),
                }
            }
        }

        /// The session's start-up settings from the component's properties. Built only when
        /// the program starts; a running program's ticks never construct them.
        fn __settings(
            deterministic: bool,
            python: &::ackee::AString,
            shutdown_grace_ms: i32,
        ) -> $crate::Settings {
            $crate::Settings {
                module: $name,
                io_driver: $io_driver || ::scripts::NEEDS_IO_DRIVER,
                deterministic,
                python: (!python.is_empty()).then(|| ::std::path::PathBuf::from(&**python)),
                shutdown_grace: ::std::time::Duration::from_millis(
                    u64::try_from(shutdown_grace_ms).unwrap_or(0),
                ),
            }
        }

        impl ::ackee::Behaviour for Orchestrator {
            fn on_begin_play(&mut self, ctx: &mut ::ackee::Context<'_>) {
                let (deterministic, python, grace) =
                    (self.deterministic, &self.python, self.shutdown_grace_ms);
                self.session
                    .begin(ctx, || __settings(deterministic, python, grace));
            }

            fn on_tick(&mut self, ctx: &mut ::ackee::Context<'_>, delta_seconds: f32) {
                let (deterministic, python, grace) =
                    (self.deterministic, &self.python, self.shutdown_grace_ms);
                self.session.tick(
                    ctx,
                    || __settings(deterministic, python, grace),
                    delta_seconds,
                );
            }

            fn on_fixed_tick(&mut self, ctx: &mut ::ackee::Context<'_>, step_seconds: f32) {
                let (deterministic, python, grace) =
                    (self.deterministic, &self.python, self.shutdown_grace_ms);
                self.session.fixed_tick(
                    ctx,
                    || __settings(deterministic, python, grace),
                    step_seconds,
                );
            }

            fn on_end_play(&mut self, ctx: &mut ::ackee::Context<'_>) {
                self.session.end(ctx);
            }
        }

        #[::ackee::functions]
        impl Orchestrator {
            /// Sends a message to the program's `on message(name, payload)` handlers, which
            /// run on its next tick. Returns false if the program isn't running.
            #[function(graph)]
            fn send(&mut self, _ctx: &mut ::ackee::Context<'_>, name: &str, payload: &str) -> bool {
                self.session.send(name, payload)
            }

            /// Whether the program is running.
            #[function(graph)]
            fn is_running(&mut self, _ctx: &mut ::ackee::Context<'_>) -> bool {
                self.session.is_running()
            }

            /// Whether this Orchestrator was refused because another one in the same world
            /// already runs this module's program.
            #[function(graph)]
            fn is_duplicate(&mut self, _ctx: &mut ::ackee::Context<'_>) -> bool {
                self.session.is_duplicate()
            }
        }

        ::ackee::module!($name, [Orchestrator], language = orchestrate);
    };
}
