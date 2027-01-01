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

// ----- Data components, module resources and systems (ABI 1.52, Phase 26) ---------------------

#define ACKEE_DETAIL_DATA_FIELD(Field) \
    collector.add<decltype(value.Field)>(#Field, &value.Field, ::ackee::detail::field_options_of<ackee_type>(#Field));

#define ACKEE_DETAIL_EXPAND(x) x
#define ACKEE_DETAIL_FE_1(M, x) M(x)
#define ACKEE_DETAIL_FE_2(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_1(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_3(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_2(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_4(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_3(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_5(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_4(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_6(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_5(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_7(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_6(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_8(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_7(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_9(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_8(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_10(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_9(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_11(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_10(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_12(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_11(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_13(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_12(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_14(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_13(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_15(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_14(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_16(M, x, ...) M(x) ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_15(M, __VA_ARGS__))
#define ACKEE_DETAIL_FE_PICK(_1, _2, _3, _4, _5, _6, _7, _8, _9, _10, _11, _12, _13, _14, _15, _16, NAME, ...) NAME
#define ACKEE_DETAIL_FOR_EACH(M, ...)                                                                   \
    ACKEE_DETAIL_EXPAND(ACKEE_DETAIL_FE_PICK(__VA_ARGS__, ACKEE_DETAIL_FE_16, ACKEE_DETAIL_FE_15,        \
                                             ACKEE_DETAIL_FE_14, ACKEE_DETAIL_FE_13, ACKEE_DETAIL_FE_12, \
                                             ACKEE_DETAIL_FE_11, ACKEE_DETAIL_FE_10, ACKEE_DETAIL_FE_9,  \
                                             ACKEE_DETAIL_FE_8, ACKEE_DETAIL_FE_7, ACKEE_DETAIL_FE_6,    \
                                             ACKEE_DETAIL_FE_5, ACKEE_DETAIL_FE_4, ACKEE_DETAIL_FE_3,    \
                                             ACKEE_DETAIL_FE_2, ACKEE_DETAIL_FE_1)(M, __VA_ARGS__))

/// Makes a trivially copyable, standard-layout struct a data component (ABI 1.52), listing the
/// fields the engine reflects (all of them, usually). Use at global namespace scope, after the
/// struct:
///
///     struct Health { float hp = 100.0f; float max = 100.0f; };
///     ACKEE_DATA(Health, hp, max);
///
/// Give a field options with `ACKEE_DATA_FIELD(Health, max, ackee::replicated)`.
#define ACKEE_DATA(Type, ...)                                                                          \
    template <>                                                                                        \
    struct ackee::TermTraits<Type> {                                                                   \
        static constexpr std::string_view name = ::ackee::detail::unqualified(#Type);                  \
        static constexpr bool writable = true;                                                         \
    };                                                                                                 \
    [[maybe_unused]] static const ::ackee::detail::DataRegistrar<Type> ACKEE_DETAIL_CONCAT(            \
        ackee_data_, __LINE__){                                                                        \
        #Type,                                                                                         \
        [](::ackee::detail::FieldCollector& collector, const Type& value) {                            \
            using ackee_type = Type;                                                                   \
            ACKEE_DETAIL_FOR_EACH(ACKEE_DETAIL_DATA_FIELD, __VA_ARGS__)                                \
        },                                                                                             \
        false, 0}

/// Makes a trivially copyable struct a module resource (ABI 1.52), under the data components'
/// rules. `ACKEE_RESOURCE_REPLICATED` sends its whole value to clients;
/// `ACKEE_RESOURCE_PERSISTENT` keeps it across scene changes (without it a scene change resets
/// it to its defaults); `ACKEE_RESOURCE_FLAGS` takes both:
/// `ACKEE_RESOURCE_FLAGS(Score, ACKEE_DATA_REPLICATED | ACKEE_DATA_PERSISTENT, best, runs)`.
#define ACKEE_RESOURCE(Type, ...) ACKEE_DETAIL_RESOURCE(Type, 0, __VA_ARGS__)
#define ACKEE_RESOURCE_REPLICATED(Type, ...) ACKEE_DETAIL_RESOURCE(Type, ACKEE_DATA_REPLICATED, __VA_ARGS__)
#define ACKEE_RESOURCE_PERSISTENT(Type, ...) ACKEE_DETAIL_RESOURCE(Type, ACKEE_DATA_PERSISTENT, __VA_ARGS__)
#define ACKEE_RESOURCE_FLAGS(Type, Flags, ...) ACKEE_DETAIL_RESOURCE(Type, Flags, __VA_ARGS__)
#define ACKEE_DETAIL_RESOURCE(Type, Flags, ...)                                                        \
    template <>                                                                                        \
    struct ackee::ResourceTraits<Type> {                                                               \
        static constexpr std::string_view name = ::ackee::detail::unqualified(#Type);                  \
    };                                                                                                 \
    [[maybe_unused]] static const ::ackee::detail::DataRegistrar<Type> ACKEE_DETAIL_CONCAT(            \
        ackee_resource_, __LINE__){                                                                    \
        #Type,                                                                                         \
        [](::ackee::detail::FieldCollector& collector, const Type& value) {                            \
            using ackee_type = Type;                                                                   \
            ACKEE_DETAIL_FOR_EACH(ACKEE_DETAIL_DATA_FIELD, __VA_ARGS__)                                \
        },                                                                                             \
        true, Flags}

/// Gives a data component's or resource's field the options a property takes:
/// `ACKEE_DATA_FIELD(Health, max, ackee::replicated, ackee::range(0, 100));`
#define ACKEE_DATA_FIELD(Type, Field, ...)                                                             \
    [[maybe_unused]] static const ::ackee::detail::DataFieldRegistrar<Type> ACKEE_DETAIL_CONCAT(       \
        ackee_data_field_, __LINE__){#Field, ::ackee::detail::field_meta(__VA_ARGS__)}

/// Makes a free function a system (ABI 1.52). Its parameters are its declaration:
/// `ackee::SystemCtx&`, `ackee::Query<...>`, `ackee::Res<R>`, `ackee::ResMut<R>` and
/// `ackee::Commands&`. Options: a stage (`ackee::pre_update`, `fixed_update`, `update`,
/// `post_update`), `ackee::parallel_system`, `ackee::main_thread`, `ackee::predicted`,
/// `ackee::before("label")`, `ackee::after("label")` and `ackee::replaces("label")` (ABI 1.56:
/// runs in place of that engine rule of the same stage), and one trigger (ABI 1.58):
/// `ackee::on_event("name")`, `ackee::on_added<T>()`, `ackee::on_changed<T>()` or
/// `ackee::on_removed<T>()`, with `ackee::Events` as a parameter to read what fired it.
#define ACKEE_SYSTEM(Function, ...)                                                                    \
    [[maybe_unused]] static const ::ackee::detail::SystemRegistrar<&Function> ACKEE_DETAIL_CONCAT(     \
        ackee_system_, __LINE__){#Function, ::ackee::detail::system_options(__VA_ARGS__)}

/// A function that rules declared in data call by name, as `module.Name` (ABI 1.59, ADR 0159).
/// Its parameters are the rule's `params`, of any type a component's function takes but an
/// entity; `ackee::params` names them. The body has a component's engine access, with `entity()`
/// the entity the rule is for and `events()` what fired it.
///
///     ACKEE_RULE_FUNCTION(set_light, (float lumens), ackee::params("lumens")) {
///         if (auto* light = data_mut<ackee::PointLight>(entity())) {
///             light->intensity = lumens;
///         }
///     }
#define ACKEE_RULE_FUNCTION(Name, Parameters, ...)                                                     \
    namespace {                                                                                        \
    struct ackee_rule_##Name final : ::ackee::RuleFunction {                                           \
        static constexpr const char* ackee_type_name = #Name;                                          \
        void call Parameters;                                                                          \
    };                                                                                                 \
    [[maybe_unused]] const ::ackee::detail::RuleFunctionRegistrar<&ackee_rule_##Name::call>            \
        ackee_rule_registrar_##Name{#Name, ::ackee::detail::function_options(__VA_ARGS__)};            \
    }                                                                                                  \
    void ackee_rule_##Name::call Parameters

/// `ACKEE_SYSTEM` with a name of its own, for a function whose name cannot be the system's
/// (`ACKEE_SYSTEM_NAMED(catch_, "catch", ackee::update)`).
#define ACKEE_SYSTEM_NAMED(Function, Name, ...)                                                        \
    [[maybe_unused]] static const ::ackee::detail::SystemRegistrar<&Function> ACKEE_DETAIL_CONCAT(     \
        ackee_system_, __LINE__){Name, ::ackee::detail::system_options(__VA_ARGS__)}
