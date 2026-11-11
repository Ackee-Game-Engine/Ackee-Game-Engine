// Ackee C++ SDK — reflection (ABI 1.4): strings, arrays, asset paths, enums, structs,
// property metadata, and the values passed to functions and events.
#pragma once

#include "config.hpp"
#include "math.hpp"
#include "types.hpp"

#include <array>
#include <bit>
#include <concepts>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <deque>
#include <initializer_list>
#include <memory>
#include <new>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <vector>

namespace ackee {

/// Four floats.
struct Vec4 {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float w = 0.0f;

    friend constexpr bool operator==(Vec4 a, Vec4 b) noexcept {
        return a.x == b.x && a.y == b.y && a.z == b.z && a.w == b.w;
    }
};

/// A 4x4 matrix, column-major.
struct Mat4 {
    std::array<float, 16> m{1.0f, 0.0f, 0.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f,
                            0.0f, 0.0f, 1.0f, 0.0f, 0.0f, 0.0f, 0.0f, 1.0f};

    friend constexpr bool operator==(const Mat4& a, const Mat4& b) noexcept { return a.m == b.m; }
};

namespace detail {

[[nodiscard]] inline const AckeeApi& require_api() {
    if (const AckeeApi* api = api_storage()) {
        return *api;
    }
    throw std::logic_error("ackee: strings and arrays need the engine; use them once the module is loaded");
}

} // namespace detail

// ----- Strings -------------------------------------------------------------------------------

/// A string property: UTF-8 text in an engine-allocated buffer, so the engine can write it
/// (hot reload, scenes, saves) and this object frees it. Converts to `std::string_view`.
class String {
public:
    String() noexcept = default;
    String(std::string_view text) { assign(text); }       // NOLINT(google-explicit-constructor)
    String(const char* text) : String(std::string_view(text)) {} // NOLINT(google-explicit-constructor)
    String(const std::string& text) : String(std::string_view(text)) {} // NOLINT
    String(const String& other) { assign(other.view()); }
    String(String&& other) noexcept : raw_(std::exchange(other.raw_, AckeeString{})) {}
    String& operator=(const String& other) {
        if (this != &other) {
            assign(other.view());
        }
        return *this;
    }
    String& operator=(String&& other) noexcept {
        if (this != &other) {
            release();
            raw_ = std::exchange(other.raw_, AckeeString{});
        }
        return *this;
    }
    String& operator=(std::string_view text) {
        assign(text);
        return *this;
    }
    String& operator=(const char* text) { return *this = std::string_view(text); }
    String& operator=(const std::string& text) { return *this = std::string_view(text); }
    ~String() { release(); }

    [[nodiscard]] std::string_view view() const noexcept {
        return raw_.data != nullptr ? std::string_view(raw_.data, raw_.length) : std::string_view{};
    }
    operator std::string_view() const noexcept { return view(); } // NOLINT(google-explicit-constructor)
    [[nodiscard]] std::string str() const { return std::string(view()); }
    [[nodiscard]] std::size_t size() const noexcept { return raw_.length; }
    [[nodiscard]] bool empty() const noexcept { return raw_.length == 0; }
    [[nodiscard]] const char* data() const noexcept { return raw_.data; }

    friend bool operator==(const String& a, const String& b) noexcept { return a.view() == b.view(); }
    template <class S>
        requires(!std::same_as<S, String>) && std::convertible_to<const S&, std::string_view>
    friend bool operator==(const String& a, const S& b) noexcept {
        return a.view() == std::string_view(b);
    }

private:
    void assign(std::string_view text) {
        if (text.empty() && raw_.data == nullptr) {
            return;
        }
        detail::require_api().string_assign(nullptr, &raw_, text.data(), text.size());
    }
    void release() noexcept {
        if (raw_.data != nullptr) {
            if (const AckeeApi* api = detail::api_storage()) {
                api->string_release(nullptr, &raw_);
            }
        }
        raw_ = AckeeString{};
    }

    AckeeString raw_{};
};

/// A path to an asset, relative to the game's asset directory.
class AssetPath {
public:
    AssetPath() noexcept = default;
    AssetPath(std::string_view path) : path_(path) {} // NOLINT(google-explicit-constructor)
    AssetPath(const char* path) : path_(path) {}      // NOLINT(google-explicit-constructor)

    [[nodiscard]] std::string_view view() const noexcept { return path_.view(); }
    operator std::string_view() const noexcept { return view(); } // NOLINT(google-explicit-constructor)
    [[nodiscard]] bool empty() const noexcept { return path_.empty(); }

    friend bool operator==(const AssetPath& a, const AssetPath& b) noexcept { return a.path_ == b.path_; }
    template <class S>
        requires(!std::same_as<S, AssetPath>) && (!std::same_as<S, String>) &&
                std::convertible_to<const S&, std::string_view>
    friend bool operator==(const AssetPath& a, const S& b) noexcept {
        return a.view() == std::string_view(b);
    }

private:
    String path_;
};

// ----- Type descriptions -------------------------------------------------------------------

/// Specialize with ACKEE_ENUM to use an `enum class : std::int32_t` as a property,
/// array element, parameter or result.
template <class T>
struct EnumTraits;

namespace detail {

class TypeRegistry;

struct SimpleTypeInfo {
    static constexpr std::uint32_t element_type = 0;
    static constexpr std::uint32_t array_length = 0;
    [[nodiscard]] static const char* type_name() noexcept { return nullptr; }
    static void register_types(TypeRegistry&) {}
};

/// What the engine needs to know about a property type. Not a property type unless
/// specialized.
template <class T>
struct TypeInfo {};

template <class T>
concept HasTypeInfo = requires {
    { TypeInfo<T>::type } -> std::convertible_to<std::uint32_t>;
};

#define ACKEE_DETAIL_SIMPLE_TYPE(Type, Id)                     \
    template <>                                                \
    struct TypeInfo<Type> : SimpleTypeInfo {                   \
        static constexpr std::uint32_t type = Id;              \
    }

ACKEE_DETAIL_SIMPLE_TYPE(bool, ACKEE_PROPERTY_BOOL);
ACKEE_DETAIL_SIMPLE_TYPE(std::int32_t, ACKEE_PROPERTY_I32);
ACKEE_DETAIL_SIMPLE_TYPE(std::int64_t, ACKEE_PROPERTY_I64);
ACKEE_DETAIL_SIMPLE_TYPE(std::uint32_t, ACKEE_PROPERTY_U32);
ACKEE_DETAIL_SIMPLE_TYPE(std::uint64_t, ACKEE_PROPERTY_U64);
ACKEE_DETAIL_SIMPLE_TYPE(float, ACKEE_PROPERTY_F32);
ACKEE_DETAIL_SIMPLE_TYPE(double, ACKEE_PROPERTY_F64);
ACKEE_DETAIL_SIMPLE_TYPE(Vec2, ACKEE_PROPERTY_VEC2);
ACKEE_DETAIL_SIMPLE_TYPE(Vec3, ACKEE_PROPERTY_VEC3);
ACKEE_DETAIL_SIMPLE_TYPE(Vec4, ACKEE_PROPERTY_VEC4);
ACKEE_DETAIL_SIMPLE_TYPE(Quat, ACKEE_PROPERTY_QUAT);
ACKEE_DETAIL_SIMPLE_TYPE(Color, ACKEE_PROPERTY_COLOR);
ACKEE_DETAIL_SIMPLE_TYPE(Mat4, ACKEE_PROPERTY_MAT4);
ACKEE_DETAIL_SIMPLE_TYPE(Entity, ACKEE_PROPERTY_ENTITY);
ACKEE_DETAIL_SIMPLE_TYPE(String, ACKEE_PROPERTY_STRING);
ACKEE_DETAIL_SIMPLE_TYPE(AssetPath, ACKEE_PROPERTY_ASSET);

#undef ACKEE_DETAIL_SIMPLE_TYPE

template <class T>
concept ReflectedEnum = std::is_enum_v<T> && requires { EnumTraits<T>::type_name; };

template <class T>
concept ReflectedStruct = std::is_class_v<T> && requires {
    { T::ackee_struct_name } -> std::convertible_to<const char*>;
};

/// The last `::`-separated part of a name.
[[nodiscard]] constexpr const char* short_name(const char* name) noexcept {
    const char* last = name;
    for (const char* p = name; *p != '\0'; ++p) {
        if (p[0] == ':' && p[1] == ':') {
            last = p + 2;
        }
    }
    return last;
}

/// Types that can be elements of arrays: property types other than arrays.
template <class T>
concept ArrayElement = HasTypeInfo<T> && TypeInfo<T>::type != ACKEE_PROPERTY_ARRAY &&
                       TypeInfo<T>::type != ACKEE_PROPERTY_FIXED_ARRAY;

} // namespace detail

/// Types a reflected property can have.
template <class T>
concept PropertyValue = detail::HasTypeInfo<T>;

// ----- Arrays --------------------------------------------------------------------------------

/// A dynamic array property in an engine-allocated buffer. Elements are relocated by
/// copying bytes when the array grows, and elements the engine creates start as zero
/// bytes, which is how every property type is designed to work.
template <class T>
    requires detail::ArrayElement<T>
class Array {
public:
    using value_type = T;
    using iterator = T*;
    using const_iterator = const T*;

    Array() noexcept = default;
    Array(std::initializer_list<T> values) {
        for (const T& value : values) {
            push_back(value);
        }
    }
    Array(const Array& other) {
        for (const T& value : other) {
            push_back(value);
        }
    }
    Array(Array&& other) noexcept : raw_(std::exchange(other.raw_, AckeeArray{})) {}
    Array& operator=(const Array& other) {
        if (this != &other) {
            clear();
            for (const T& value : other) {
                push_back(value);
            }
        }
        return *this;
    }
    Array& operator=(Array&& other) noexcept {
        if (this != &other) {
            destroy();
            raw_ = std::exchange(other.raw_, AckeeArray{});
        }
        return *this;
    }
    ~Array() { destroy(); }

    [[nodiscard]] std::size_t size() const noexcept { return raw_.length; }
    [[nodiscard]] bool empty() const noexcept { return raw_.length == 0; }
    [[nodiscard]] T* data() noexcept { return static_cast<T*>(raw_.data); }
    [[nodiscard]] const T* data() const noexcept { return static_cast<const T*>(raw_.data); }
    [[nodiscard]] T* begin() noexcept { return data(); }
    [[nodiscard]] T* end() noexcept { return data() + size(); }
    [[nodiscard]] const T* begin() const noexcept { return data(); }
    [[nodiscard]] const T* end() const noexcept { return data() + size(); }
    [[nodiscard]] T& operator[](std::size_t i) noexcept { return data()[i]; }
    [[nodiscard]] const T& operator[](std::size_t i) const noexcept { return data()[i]; }
    [[nodiscard]] T& back() noexcept { return data()[size() - 1]; }

    void push_back(const T& value) { ::new (grow()) T(value); }
    void push_back(T&& value) { ::new (grow()) T(std::move(value)); }
    template <class... Args>
    T& emplace_back(Args&&... args) {
        return *::new (grow()) T(std::forward<Args>(args)...);
    }
    void pop_back() {
        if (!empty()) {
            std::destroy_at(&back());
            set_length(raw_.length - 1);
        }
    }
    void clear() {
        std::destroy(begin(), end());
        if (raw_.length > 0) {
            set_length(0);
        }
    }

    friend bool operator==(const Array& a, const Array& b) {
        if (a.size() != b.size()) {
            return false;
        }
        for (std::size_t i = 0; i < a.size(); ++i) {
            if (!(a[i] == b[i])) {
                return false;
            }
        }
        return true;
    }

private:
    void set_length(std::uint32_t length) {
        if (detail::require_api().array_resize(nullptr, &raw_, sizeof(T), alignof(T), length) != ACKEE_OK) {
            throw std::bad_alloc();
        }
    }
    /// Adds a zero-byte slot and returns it (the caller constructs into it).
    T* grow() {
        set_length(raw_.length + 1);
        return data() + (size() - 1);
    }
    void destroy() noexcept {
        if (raw_.data == nullptr) {
            return;
        }
        std::destroy(begin(), end());
        if (const AckeeApi* api = detail::api_storage()) {
            api->array_release(nullptr, &raw_, sizeof(T), alignof(T));
        }
        raw_ = AckeeArray{};
    }

    AckeeArray raw_{};
};

namespace detail {

template <class T>
struct TypeInfo<Array<T>> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_ARRAY;
    static constexpr std::uint32_t element_type = TypeInfo<T>::type;
    static constexpr std::uint32_t array_length = 0;
    [[nodiscard]] static const char* type_name() noexcept { return TypeInfo<T>::type_name(); }
    static void register_types(TypeRegistry& registry) { TypeInfo<T>::register_types(registry); }
};

template <class T, std::size_t N>
    requires ArrayElement<T>
struct TypeInfo<std::array<T, N>> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_FIXED_ARRAY;
    static constexpr std::uint32_t element_type = TypeInfo<T>::type;
    static constexpr std::uint32_t array_length = static_cast<std::uint32_t>(N);
    [[nodiscard]] static const char* type_name() noexcept { return TypeInfo<T>::type_name(); }
    static void register_types(TypeRegistry& registry) { TypeInfo<T>::register_types(registry); }
};

// ----- Property metadata -------------------------------------------------------------------

/// Metadata attached to a property at compile time. A structural type, so it can be a
/// template argument; doubles are stored as their bits.
struct FieldMeta {
    std::uint32_t flags = 0;
    std::uint32_t quantize_bits = 0;
    std::uint64_t range_min = 0;
    std::uint64_t range_max = 0;
    std::uint64_t step = 0;
    std::uint64_t quantize_min = 0;
    std::uint64_t quantize_max = 0;
    char tooltip[160]{};
    char category[64]{};
    char notify[64]{};
};

constexpr void copy_text(char* out, std::size_t capacity, const char* text) noexcept {
    std::size_t i = 0;
    for (; i + 1 < capacity && text[i] != '\0'; ++i) {
        out[i] = text[i];
    }
    out[i] = '\0';
}

struct FlagModifier {
    std::uint32_t flags;
    constexpr void apply(FieldMeta& meta) const noexcept { meta.flags |= flags; }
};

struct RangeModifier {
    double min;
    double max;
    constexpr void apply(FieldMeta& meta) const noexcept {
        meta.flags |= ACKEE_FIELD_HAS_RANGE;
        meta.range_min = std::bit_cast<std::uint64_t>(min);
        meta.range_max = std::bit_cast<std::uint64_t>(max);
    }
};

struct StepModifier {
    double step;
    constexpr void apply(FieldMeta& meta) const noexcept {
        meta.flags |= ACKEE_FIELD_HAS_STEP;
        meta.step = std::bit_cast<std::uint64_t>(step);
    }
};

struct QuantizeModifier {
    double min;
    double max;
    std::uint32_t bits;
    constexpr void apply(FieldMeta& meta) const noexcept {
        meta.quantize_min = std::bit_cast<std::uint64_t>(min);
        meta.quantize_max = std::bit_cast<std::uint64_t>(max);
        meta.quantize_bits = bits;
    }
};

enum class TextField { Tooltip, Category, Notify };

struct TextModifier {
    TextField field;
    const char* text;
    constexpr void apply(FieldMeta& meta) const noexcept {
        switch (field) {
            case TextField::Tooltip: copy_text(meta.tooltip, sizeof(meta.tooltip), text); break;
            case TextField::Category: copy_text(meta.category, sizeof(meta.category), text); break;
            case TextField::Notify:
                meta.flags |= ACKEE_FIELD_REP_NOTIFY;
                copy_text(meta.notify, sizeof(meta.notify), text);
                break;
        }
    }
};

template <class... Modifiers>
[[nodiscard]] constexpr FieldMeta field_meta(const Modifiers&... modifiers) noexcept {
    FieldMeta meta{};
    (modifiers.apply(meta), ...);
    return meta;
}

[[nodiscard]] inline double from_bits(std::uint64_t bits) noexcept { return std::bit_cast<double>(bits); }

} // namespace detail

/// Property options: `ACKEE_PROPERTY(float, health, ackee::replicated, ackee::range(0, 100))`.
inline constexpr detail::FlagModifier replicated{ACKEE_FIELD_REPLICATED};
inline constexpr detail::FlagModifier save_game{ACKEE_FIELD_SAVE_GAME};
inline constexpr detail::FlagModifier transient{ACKEE_FIELD_TRANSIENT};
inline constexpr detail::FlagModifier read_only{ACKEE_FIELD_EDIT_READ_ONLY};
inline constexpr detail::FlagModifier hidden{ACKEE_FIELD_HIDDEN};
/// With `replicated`, which clients a field goes to (ABI 1.51, Phase 88c): every client but the
/// owner (who gets it once, when it learns of the entity), the owner alone, or each client once.
inline constexpr detail::FlagModifier skip_owner{ACKEE_FIELD_REP_SKIP_OWNER};
inline constexpr detail::FlagModifier owner_only{ACKEE_FIELD_REP_OWNER_ONLY};
inline constexpr detail::FlagModifier initial_only{ACKEE_FIELD_REP_INITIAL_ONLY};
[[nodiscard]] constexpr detail::RangeModifier range(double min, double max) noexcept { return {min, max}; }
[[nodiscard]] constexpr detail::StepModifier step(double step) noexcept { return {step}; }
[[nodiscard]] constexpr detail::QuantizeModifier quantize(double min, double max, std::uint32_t bits) noexcept {
    return {min, max, bits};
}
[[nodiscard]] constexpr detail::TextModifier tooltip(const char* text) noexcept {
    return {detail::TextField::Tooltip, text};
}
[[nodiscard]] constexpr detail::TextModifier category(const char* text) noexcept {
    return {detail::TextField::Category, text};
}
/// Replicated with a notification: the engine calls the component function `function`
/// when a new value arrives.
[[nodiscard]] constexpr detail::TextModifier notify(const char* function) noexcept {
    return {detail::TextField::Notify, function};
}

namespace detail {

[[nodiscard]] inline AckeeFieldExt make_field_ext(std::uint32_t element_type, std::uint32_t array_length,
                                                  const char* type_name, const FieldMeta& meta) noexcept {
    AckeeFieldExt ext{};
    ext.flags = meta.flags;
    ext.element_type = element_type;
    ext.type_name = type_name;
    ext.array_length = array_length;
    ext.quantize_bits = meta.quantize_bits;
    ext.quantize_min = from_bits(meta.quantize_min);
    ext.quantize_max = from_bits(meta.quantize_max);
    ext.range_min = from_bits(meta.range_min);
    ext.range_max = from_bits(meta.range_max);
    ext.step = from_bits(meta.step);
    ext.tooltip = meta.tooltip[0] != '\0' ? meta.tooltip : nullptr;
    ext.category = meta.category[0] != '\0' ? meta.category : nullptr;
    ext.notify = meta.notify[0] != '\0' ? meta.notify : nullptr;
    return ext;
}

/// Records property addresses while a prototype object is being constructed.
struct FieldCollector {
    std::vector<AckeeFieldInfo>* fields = nullptr;
    std::vector<AckeeFieldExt>* exts = nullptr;
    TypeRegistry* types = nullptr;
    std::uintptr_t begin = 0;
    std::size_t size = 0;

    template <class T>
    void add(const char* name, const void* address, const FieldMeta& meta) {
        const auto addr = reinterpret_cast<std::uintptr_t>(address);
        if (addr < begin || addr >= begin + size) {
            return;
        }
        fields->push_back(AckeeFieldInfo{name, TypeInfo<T>::type, static_cast<std::uint32_t>(addr - begin)});
        exts->push_back(make_field_ext(TypeInfo<T>::element_type, TypeInfo<T>::array_length,
                                       TypeInfo<T>::type_name(), meta));
        TypeInfo<T>::register_types(*types);
    }
};

inline FieldCollector*& active_collector() noexcept {
    thread_local FieldCollector* collector = nullptr;
    return collector;
}

/// Depth of properties under construction, so the members of a struct property register
/// with the struct rather than with the component around it.
inline int& property_depth() noexcept {
    thread_local int depth = 0;
    return depth;
}

/// Constructs a prototype `T` in scratch memory with `collector` active.
template <class T>
void collect_prototype(FieldCollector collector) {
    const std::align_val_t align{alignof(T)};
    void* buffer = ::operator new(sizeof(T), align);
    collector.begin = reinterpret_cast<std::uintptr_t>(buffer);
    collector.size = sizeof(T);
    FieldCollector* const saved = active_collector();
    const int saved_depth = property_depth();
    active_collector() = &collector;
    property_depth() = 0;
    try {
        T* prototype = ::new (buffer) T();
        active_collector() = saved;
        property_depth() = saved_depth;
        prototype->~T();
    } catch (...) {
        active_collector() = saved;
        property_depth() = saved_depth;
        ::operator delete(buffer, align);
        throw;
    }
    ::operator delete(buffer, align);
}

/// The enums and structs a module's properties, parameters and events use.
class TypeRegistry {
public:
    template <class E>
    void add_enum() {
        const char* name = short_name(EnumTraits<E>::type_name);
        for (const AckeeEnumInfo& info : enums_) {
            if (std::string_view(info.name) == name) {
                return;
            }
        }
        std::vector<AckeeEnumValue>& values = enum_values_.emplace_back();
        std::string_view names = EnumTraits<E>::names;
        const auto enumerators = EnumTraits<E>::values();
        for (const E value : enumerators) {
            const std::size_t comma = names.find(',');
            std::string_view label = names.substr(0, comma);
            names = comma == std::string_view::npos ? std::string_view{} : names.substr(comma + 1);
            while (!label.empty() && label.front() == ' ') {
                label.remove_prefix(1);
            }
            while (!label.empty() && label.back() == ' ') {
                label.remove_suffix(1);
            }
            values.push_back(AckeeEnumValue{strings_.emplace_back(label).c_str(), static_cast<std::int32_t>(value), 0});
        }
        enums_.push_back(AckeeEnumInfo{name, values.data(), static_cast<std::uint32_t>(values.size()), 0});
    }

    template <class S>
    void add_struct() {
        const char* name = S::ackee_struct_name;
        for (const std::string& known : struct_names_) {
            if (known == name) {
                return;
            }
        }
        struct_names_.emplace_back(name);
        StructStorage& storage = struct_storage_.emplace_back();
        collect_prototype<S>(FieldCollector{&storage.fields, &storage.exts, this, 0, 0});
        structs_.push_back(AckeeStructInfo{
            name,
            sizeof(S),
            alignof(S),
            storage.fields.data(),
            static_cast<std::uint32_t>(storage.fields.size()),
            static_cast<std::uint32_t>(sizeof(AckeeFieldExt)),
            storage.exts.data(),
        });
    }

    [[nodiscard]] const std::vector<AckeeEnumInfo>& enums() const noexcept { return enums_; }
    [[nodiscard]] const std::vector<AckeeStructInfo>& structs() const noexcept { return structs_; }

private:
    struct StructStorage {
        std::vector<AckeeFieldInfo> fields;
        std::vector<AckeeFieldExt> exts;
    };

    std::deque<std::string> strings_;
    std::deque<std::vector<AckeeEnumValue>> enum_values_;
    std::vector<AckeeEnumInfo> enums_;
    std::vector<std::string> struct_names_;
    std::deque<StructStorage> struct_storage_;
    std::vector<AckeeStructInfo> structs_;
};

template <class T>
    requires ReflectedEnum<T>
struct TypeInfo<T> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_ENUM;
    static constexpr std::uint32_t element_type = 0;
    static constexpr std::uint32_t array_length = 0;
    [[nodiscard]] static const char* type_name() noexcept { return short_name(EnumTraits<T>::type_name); }
    static void register_types(TypeRegistry& registry) { registry.add_enum<T>(); }
};

template <class T>
    requires ReflectedStruct<T>
struct TypeInfo<T> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_STRUCT;
    static constexpr std::uint32_t element_type = 0;
    static constexpr std::uint32_t array_length = 0;
    [[nodiscard]] static const char* type_name() noexcept { return T::ackee_struct_name; }
    static void register_types(TypeRegistry& registry) { registry.add_struct<T>(); }
};

// ----- Values ------------------------------------------------------------------------------

/// Conversions between C++ values and `AckeeValue` for function parameters, results and
/// event arguments.
template <class T>
struct ValueTraits {};

template <class T>
concept FunctionValue = requires(const AckeeValue& v, const T& t) {
    { ValueTraits<T>::type } -> std::convertible_to<std::uint32_t>;
    { ValueTraits<T>::from_value(v) } -> std::same_as<std::optional<T>>;
};

#define ACKEE_DETAIL_VALUE(Type, Id, Member)                                        \
    template <>                                                                     \
    struct ValueTraits<Type> {                                                      \
        static constexpr std::uint32_t type = Id;                                   \
        [[nodiscard]] static const char* type_name() noexcept { return nullptr; }   \
        static void register_types(TypeRegistry&) {}                                \
        [[nodiscard]] static AckeeValue to_value(const Type& v) noexcept {           \
            AckeeValue out{};                                                       \
            out.type_ = Id;                                                         \
            out.data.Member = v;                                                    \
            return out;                                                             \
        }                                                                           \
        [[nodiscard]] static std::optional<Type> from_value(const AckeeValue& v) noexcept { \
            if (v.type_ != Id) {                                                    \
                return std::nullopt;                                                \
            }                                                                       \
            return v.data.Member;                                                   \
        }                                                                           \
    }

ACKEE_DETAIL_VALUE(bool, ACKEE_PROPERTY_BOOL, boolean);
ACKEE_DETAIL_VALUE(std::int32_t, ACKEE_PROPERTY_I32, i32_);
ACKEE_DETAIL_VALUE(std::int64_t, ACKEE_PROPERTY_I64, i64_);
ACKEE_DETAIL_VALUE(std::uint32_t, ACKEE_PROPERTY_U32, u32_);
ACKEE_DETAIL_VALUE(std::uint64_t, ACKEE_PROPERTY_U64, u64_);
ACKEE_DETAIL_VALUE(float, ACKEE_PROPERTY_F32, f32_);
ACKEE_DETAIL_VALUE(double, ACKEE_PROPERTY_F64, f64_);

#undef ACKEE_DETAIL_VALUE

template <class T, std::uint32_t Id>
struct FourFloatValue {
    static constexpr std::uint32_t type = Id;
    [[nodiscard]] static const char* type_name() noexcept { return nullptr; }
    static void register_types(TypeRegistry&) {}
};

template <>
struct ValueTraits<Vec2> : FourFloatValue<Vec2, ACKEE_PROPERTY_VEC2> {
    [[nodiscard]] static AckeeValue to_value(const Vec2& v) noexcept {
        AckeeValue out{};
        out.type_ = type;
        out.data.vec2 = AckeeVec2{v.x, v.y};
        return out;
    }
    [[nodiscard]] static std::optional<Vec2> from_value(const AckeeValue& v) noexcept {
        if (v.type_ != type) return std::nullopt;
        return Vec2{v.data.vec2.x, v.data.vec2.y};
    }
};

template <>
struct ValueTraits<Vec3> : FourFloatValue<Vec3, ACKEE_PROPERTY_VEC3> {
    [[nodiscard]] static AckeeValue to_value(const Vec3& v) noexcept {
        AckeeValue out{};
        out.type_ = type;
        out.data.vec3 = AckeeVec3{v.x, v.y, v.z};
        return out;
    }
    [[nodiscard]] static std::optional<Vec3> from_value(const AckeeValue& v) noexcept {
        if (v.type_ != type) return std::nullopt;
        return Vec3{v.data.vec3.x, v.data.vec3.y, v.data.vec3.z};
    }
};

template <class T, std::uint32_t Id, float T::*A, float T::*B, float T::*C, float T::*D>
struct FloatsValue : FourFloatValue<T, Id> {
    [[nodiscard]] static AckeeValue to_value(const T& v) noexcept {
        AckeeValue out{};
        out.type_ = Id;
        out.data.vec4[0] = v.*A;
        out.data.vec4[1] = v.*B;
        out.data.vec4[2] = v.*C;
        out.data.vec4[3] = v.*D;
        return out;
    }
    [[nodiscard]] static std::optional<T> from_value(const AckeeValue& v) noexcept {
        if (v.type_ != Id) return std::nullopt;
        T out{};
        out.*A = v.data.vec4[0];
        out.*B = v.data.vec4[1];
        out.*C = v.data.vec4[2];
        out.*D = v.data.vec4[3];
        return out;
    }
};

template <>
struct ValueTraits<Vec4> : FloatsValue<Vec4, ACKEE_PROPERTY_VEC4, &Vec4::x, &Vec4::y, &Vec4::z, &Vec4::w> {};
template <>
struct ValueTraits<Quat> : FloatsValue<Quat, ACKEE_PROPERTY_QUAT, &Quat::x, &Quat::y, &Quat::z, &Quat::w> {};
template <>
struct ValueTraits<Color> : FloatsValue<Color, ACKEE_PROPERTY_COLOR, &Color::r, &Color::g, &Color::b, &Color::a> {};

template <>
struct ValueTraits<Entity> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_ENTITY;
    [[nodiscard]] static const char* type_name() noexcept { return nullptr; }
    static void register_types(TypeRegistry&) {}
    [[nodiscard]] static AckeeValue to_value(const Entity& e) noexcept {
        AckeeValue out{};
        out.type_ = type;
        out.data.entity = e.raw();
        return out;
    }
    [[nodiscard]] static std::optional<Entity> from_value(const AckeeValue& v) noexcept {
        if (v.type_ != type) return std::nullopt;
        return Entity{v.data.entity};
    }
};

/// Text arguments borrow the caller's bytes for the duration of the call.
template <>
struct ValueTraits<std::string_view> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_STRING;
    [[nodiscard]] static const char* type_name() noexcept { return nullptr; }
    static void register_types(TypeRegistry&) {}
    [[nodiscard]] static AckeeValue to_value(std::string_view s) noexcept {
        AckeeValue out{};
        out.type_ = type;
        out.data.string = AckeeStr{s.data(), s.size()};
        return out;
    }
    [[nodiscard]] static std::optional<std::string_view> from_value(const AckeeValue& v) noexcept {
        if (v.type_ != ACKEE_PROPERTY_STRING && v.type_ != ACKEE_PROPERTY_ASSET) return std::nullopt;
        if (v.data.string.data == nullptr) return std::string_view{};
        return std::string_view(v.data.string.data, v.data.string.length);
    }
};

template <>
struct ValueTraits<std::string> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_STRING;
    [[nodiscard]] static const char* type_name() noexcept { return nullptr; }
    static void register_types(TypeRegistry&) {}
    [[nodiscard]] static AckeeValue to_value(const std::string& s) noexcept {
        return ValueTraits<std::string_view>::to_value(s);
    }
    [[nodiscard]] static std::optional<std::string> from_value(const AckeeValue& v) {
        const auto view = ValueTraits<std::string_view>::from_value(v);
        return view ? std::optional<std::string>(std::string(*view)) : std::nullopt;
    }
};

template <class T>
    requires ReflectedEnum<T>
struct ValueTraits<T> {
    static constexpr std::uint32_t type = ACKEE_PROPERTY_ENUM;
    [[nodiscard]] static const char* type_name() noexcept { return TypeInfo<T>::type_name(); }
    static void register_types(TypeRegistry& registry) { registry.add_enum<T>(); }
    [[nodiscard]] static AckeeValue to_value(const T& v) noexcept {
        AckeeValue out{};
        out.type_ = type;
        out.data.i32_ = static_cast<std::int32_t>(v);
        return out;
    }
    [[nodiscard]] static std::optional<T> from_value(const AckeeValue& v) noexcept {
        if (v.type_ != type) return std::nullopt;
        for (const T value : EnumTraits<T>::values()) {
            if (static_cast<std::int32_t>(value) == v.data.i32_) {
                return value;
            }
        }
        return std::nullopt;
    }
};

} // namespace detail

/// A function result or event argument received from the engine.
class Value {
public:
    Value() noexcept = default;
    explicit Value(const AckeeValue& raw) noexcept : raw_(raw) {}

    [[nodiscard]] std::uint32_t type() const noexcept { return raw_.type_; }
    [[nodiscard]] const AckeeValue& raw() const noexcept { return raw_; }
    template <class T>
        requires detail::FunctionValue<T>
    [[nodiscard]] std::optional<T> as() const {
        return detail::ValueTraits<T>::from_value(raw_);
    }

private:
    AckeeValue raw_{};
};

} // namespace ackee
