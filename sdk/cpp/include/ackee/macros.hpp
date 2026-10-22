// Ackee C++ SDK — declaration macros.
//
// Included by <ackee/ackee.hpp>. When using `import ackee;`, include this header
// after the import (C++ modules cannot export macros).
#pragma once

/// Marks a class as an Ackee component. Place it first in the class body; it leaves
/// the access specifier at `private:`.
///
///     class Spinner : public ackee::Component {
///         ACKEE_COMPONENT(Spinner)
///     public:
///         ACKEE_PROPERTY(float, degrees_per_second) = 90.0f;
///         void on_tick(float dt) override;
///     };
///     ACKEE_REGISTER(Spinner);
#define ACKEE_COMPONENT(Name)                                    \
public:                                                          \
    static constexpr const char* ackee_type_name = #Name;       \
    using ackee_self = Name;                                     \
                                                                 \
private:

/// Declares a reflected member: `ACKEE_PROPERTY(float, speed) = 1.0f;`, optionally with
/// options: `ACKEE_PROPERTY(float, health, ackee::replicated, ackee::range(0, 100)) = 100;`
/// (see `ackee::replicated`, `save_game`, `transient`, `read_only`, `hidden`, `range`,
/// `step`, `quantize`, `tooltip`, `category` and `notify`). Name types containing commas
/// through an alias: `using Slots = std::array<int, 3>;`.
#define ACKEE_PROPERTY(Type, Name, ...) \
    ::ackee::Property<Type, #Name, ::ackee::detail::field_meta(__VA_ARGS__)> Name

/// Marks a struct as usable in properties and arrays. Members declared with
/// ACKEE_PROPERTY are reflected. The struct must be default-constructible and valid when
/// the engine creates it as zero bytes, which holds for structs of property types.
///
///     struct Stats {
///         ACKEE_STRUCT(Stats)
///         ACKEE_PROPERTY(float, health) = 100.0f;
///     };
#define ACKEE_STRUCT(Name) static constexpr const char* ackee_struct_name = #Name;

/// Makes an `enum class : std::int32_t` usable in properties, arrays, parameters and
/// results. Use at global namespace scope and list every enumerator:
/// `ACKEE_ENUM(Mood, Calm, Angry, Sleepy);`
#define ACKEE_ENUM(Type, ...)                                                   \
    template <>                                                                 \
    struct ackee::EnumTraits<Type> {                                            \
        static constexpr const char* type_name = #Type;                         \
        static constexpr std::string_view names = #__VA_ARGS__;                 \
        [[nodiscard]] static constexpr auto values() noexcept {                 \
            using enum Type;                                                    \
            return std::array{__VA_ARGS__};                                     \
        }                                                                       \
    }

/// Exposes member functions to the engine, other modules and visual scripts. Place it in
/// the class body after the functions it lists; it leaves the access specifier at
/// `private:`.
///
///     bool open(float speed);
///     ACKEE_FUNCTIONS(
///         ACKEE_FUNCTION(open, ackee::graph, ackee::params("speed")))
#define ACKEE_FUNCTIONS(...)                                                    \
public:                                                                         \
    static void ackee_register_functions(::ackee::detail::FunctionList& list) { \
        list.add_all(__VA_ARGS__);                                              \
    }                                                                           \
                                                                                \
private:

/// One function for ACKEE_FUNCTIONS, with options: `ackee::pure`, `graph`, `server`,
/// `client`, `multicast`, `reliable`, and `ackee::params("a", "b")` to name the
/// parameters (C++ can't see their names).
#define ACKEE_FUNCTION(Name, ...) \
    ::ackee::detail::make_function<&ackee_self::Name>(#Name, ::ackee::detail::function_options(__VA_ARGS__))

/// One RPC for ACKEE_FUNCTIONS: ACKEE_FUNCTION that must name where it runs (`ackee::server`,
/// `ackee::client` or `ackee::multicast`; also `ackee::reliable` and `ackee::params`). Call it
/// with `rpc(&Self::Name, args...)`.
#define ACKEE_RPC(Name, ...)                                                                   \
    ([] {                                                                                      \
        static_assert(::ackee::detail::has_rpc_kind(::ackee::detail::function_options(__VA_ARGS__)), \
                      "ACKEE_RPC needs ackee::server, ackee::client or ackee::multicast");     \
    }(),                                                                                       \
     ::ackee::detail::make_function<&ackee_self::Name>(#Name, ::ackee::detail::function_options(__VA_ARGS__)))

/// Declares the events a component emits with `emit_event`; it leaves the access specifier
/// at `private:`.
///
///     ACKEE_EVENTS(
///         ACKEE_EVENT(opened, ackee::param<float>("speed")),
///         ACKEE_EVENT(closed))
#define ACKEE_EVENTS(...)                                                  \
public:                                                                    \
    static void ackee_register_events(::ackee::detail::EventList& list) {  \
        list.add_all(__VA_ARGS__);                                         \
    }                                                                      \
                                                                           \
private:

/// One event for ACKEE_EVENTS: a name, then its parameters as `ackee::param<T>("name")`.
#define ACKEE_EVENT(Name, ...) ::ackee::detail::make_event(#Name, ::ackee::detail::event_params(__VA_ARGS__))

#define ACKEE_DETAIL_CONCAT_IMPL(a, b) a##b
#define ACKEE_DETAIL_CONCAT(a, b) ACKEE_DETAIL_CONCAT_IMPL(a, b)

/// Registers a component class with this module. Use once per class, at namespace scope.
/// Options may follow the type:
///
///     ACKEE_REGISTER(Spinner);
///     ACKEE_REGISTER(Mover, ackee::parallel);
///
/// `ackee::parallel` lets the engine tick several of the type's entities at once, on different
/// threads. It is a promise about `on_tick` and `on_fixed_tick`: they may touch **their own**
/// entity and fields and queue engine requests, and nothing else — no statics, no globals, no
/// other entity's components. Any other engine call returns its default and is logged once for
/// the type. Nothing can check the promise for you.
/// Makes a registered component a test (ABI 1.30, Phase 44d), named after it: `ackee test` loads
/// `scene` headless, spawns an entity with the component and plays at most `frames` frames while
/// the component checks the world and reports with `test_fail`, `check` and `test_pass`.
/// `ACKEE_TEST_REPLAY` replays an input recording too.
#define ACKEE_TEST(Type, scene, frames) ACKEE_TEST_REPLAY(Type, scene, nullptr, frames)
#define ACKEE_TEST_REPLAY(Type, scene, replay, frames)                                               \
    [[maybe_unused]] static const ::ackee::detail::TestRegistrar ACKEE_DETAIL_CONCAT(               \
        ackee_test_, __LINE__){#Type, scene, replay, frames}

/// The components a registered component requires (ABI 1.49), added with their defaults whenever
/// it is added to an entity without them. Use beside `ACKEE_REGISTER`, at namespace scope:
///
///     ACKEE_REGISTER(Ward);
///     ACKEE_REQUIRE(Ward, "Shield", "Transform");
///
/// Each is named as `Component::require_component` names one -- this module's own types by their
/// names first -- and declared in the module, so they hold from the moment it loads until it
/// unloads. An older engine ignores them.
#define ACKEE_REQUIRE(Type, ...)                                                                    \
    [[maybe_unused]] static const ::ackee::detail::RequireRegistrar<Type> ACKEE_DETAIL_CONCAT(      \
        ackee_require_, __LINE__){__VA_ARGS__}

#define ACKEE_REGISTER(Type, ...)                                                                   \
    [[maybe_unused]] static const ::ackee::detail::Registrar<Type> ACKEE_DETAIL_CONCAT(             \
        ackee_registrar_, __LINE__){::ackee::detail::component_flags(__VA_ARGS__)}
