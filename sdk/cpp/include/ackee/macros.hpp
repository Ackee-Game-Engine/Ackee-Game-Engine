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
                                                                 \
private:

/// Declares a reflected member: `ACKEE_PROPERTY(float, speed) = 1.0f;`
#define ACKEE_PROPERTY(Type, Name) ::ackee::Property<Type, #Name> Name

#define ACKEE_DETAIL_CONCAT_IMPL(a, b) a##b
#define ACKEE_DETAIL_CONCAT(a, b) ACKEE_DETAIL_CONCAT_IMPL(a, b)

/// Registers a component class with this module. Use once per class, at namespace scope.
#define ACKEE_REGISTER(Type)                                                                        \
    [[maybe_unused]] static const ::ackee::detail::Registrar<Type> ACKEE_DETAIL_CONCAT(               \
        ackee_registrar_, __LINE__){}
