// Ackee C++ SDK — entities, keys, logging and other basic engine types.
#pragma once

#include "config.hpp"
#include "version.hpp"

#include <cstddef>
#include <cstdint>
#include <format>
#include <string>
#include <string_view>
#include <utility>

namespace ackee {

class Entity {
public:
    constexpr Entity() noexcept = default;
    constexpr explicit Entity(AckeeEntity raw) noexcept : raw_(raw) {}

    [[nodiscard]] constexpr std::uint32_t index() const noexcept { return raw_.index; }
    [[nodiscard]] constexpr std::uint32_t generation() const noexcept { return raw_.generation; }
    [[nodiscard]] constexpr AckeeEntity raw() const noexcept { return raw_; }

    friend constexpr bool operator==(const Entity& a, const Entity& b) noexcept {
        return a.raw_.index == b.raw_.index && a.raw_.generation == b.raw_.generation;
    }

private:
    AckeeEntity raw_{};
};

enum class Key : std::uint32_t {
    A = ACKEE_KEY_A, B = ACKEE_KEY_B, C = ACKEE_KEY_C, D = ACKEE_KEY_D, E = ACKEE_KEY_E,
    F = ACKEE_KEY_F, G = ACKEE_KEY_G, H = ACKEE_KEY_H, I = ACKEE_KEY_I, J = ACKEE_KEY_J,
    K = ACKEE_KEY_K, L = ACKEE_KEY_L, M = ACKEE_KEY_M, N = ACKEE_KEY_N, O = ACKEE_KEY_O,
    P = ACKEE_KEY_P, Q = ACKEE_KEY_Q, R = ACKEE_KEY_R, S = ACKEE_KEY_S, T = ACKEE_KEY_T,
    U = ACKEE_KEY_U, V = ACKEE_KEY_V, W = ACKEE_KEY_W, X = ACKEE_KEY_X, Y = ACKEE_KEY_Y,
    Z = ACKEE_KEY_Z,
    Digit0 = ACKEE_KEY_DIGIT_0, Digit1 = ACKEE_KEY_DIGIT_1, Digit2 = ACKEE_KEY_DIGIT_2,
    Digit3 = ACKEE_KEY_DIGIT_3, Digit4 = ACKEE_KEY_DIGIT_4, Digit5 = ACKEE_KEY_DIGIT_5,
    Digit6 = ACKEE_KEY_DIGIT_6, Digit7 = ACKEE_KEY_DIGIT_7, Digit8 = ACKEE_KEY_DIGIT_8,
    Digit9 = ACKEE_KEY_DIGIT_9,
    Space = ACKEE_KEY_SPACE, Enter = ACKEE_KEY_ENTER, Escape = ACKEE_KEY_ESCAPE,
    Tab = ACKEE_KEY_TAB, Backspace = ACKEE_KEY_BACKSPACE,
    Left = ACKEE_KEY_LEFT, Right = ACKEE_KEY_RIGHT, Up = ACKEE_KEY_UP, Down = ACKEE_KEY_DOWN,
    ShiftLeft = ACKEE_KEY_SHIFT_LEFT, ShiftRight = ACKEE_KEY_SHIFT_RIGHT,
    ControlLeft = ACKEE_KEY_CONTROL_LEFT, ControlRight = ACKEE_KEY_CONTROL_RIGHT,
    AltLeft = ACKEE_KEY_ALT_LEFT, AltRight = ACKEE_KEY_ALT_RIGHT,
    Backquote = ACKEE_KEY_BACKQUOTE, Minus = ACKEE_KEY_MINUS, Equal = ACKEE_KEY_EQUAL,
    Period = ACKEE_KEY_PERIOD, F1 = ACKEE_KEY_F1,
    // ABI 1.51: never down on an older host.
    Home = ACKEE_KEY_HOME, End = ACKEE_KEY_END, Delete = ACKEE_KEY_DELETE,
};

enum class MouseButton : std::uint32_t {
    Left = ACKEE_MOUSE_LEFT,
    Right = ACKEE_MOUSE_RIGHT,
    Middle = ACKEE_MOUSE_MIDDLE,
};

/// Which pad a call reads (ABI 1.17): `Pad::player()`, the one used last, or one by its slot.
class Pad {
public:
    /// The player's pad: whichever was used last. What a single-player game reads.
    [[nodiscard]] static constexpr Pad player() noexcept { return Pad{ACKEE_PAD_PLAYER}; }
    /// A pad by its slot, 0 to 7, which it keeps while it stays connected.
    [[nodiscard]] static constexpr Pad slot(std::uint32_t slot) noexcept { return Pad{slot + 1}; }
    [[nodiscard]] constexpr std::uint32_t raw() const noexcept { return raw_; }
    friend constexpr bool operator==(Pad a, Pad b) noexcept { return a.raw_ == b.raw_; }

private:
    explicit constexpr Pad(std::uint32_t raw) noexcept : raw_(raw) {}
    std::uint32_t raw_;
};

/// A pad button, by position: `South` is A on Xbox, cross on PlayStation, B on Nintendo.
enum class PadButton : std::uint32_t {
    South = ACKEE_PAD_BUTTON_SOUTH, East = ACKEE_PAD_BUTTON_EAST,
    West = ACKEE_PAD_BUTTON_WEST, North = ACKEE_PAD_BUTTON_NORTH,
    LeftBumper = ACKEE_PAD_BUTTON_LEFT_BUMPER, RightBumper = ACKEE_PAD_BUTTON_RIGHT_BUMPER,
    LeftTrigger = ACKEE_PAD_BUTTON_LEFT_TRIGGER, RightTrigger = ACKEE_PAD_BUTTON_RIGHT_TRIGGER,
    Select = ACKEE_PAD_BUTTON_SELECT, Start = ACKEE_PAD_BUTTON_START,
    LeftStick = ACKEE_PAD_BUTTON_LEFT_STICK, RightStick = ACKEE_PAD_BUTTON_RIGHT_STICK,
    DPadUp = ACKEE_PAD_BUTTON_DPAD_UP, DPadDown = ACKEE_PAD_BUTTON_DPAD_DOWN,
    DPadLeft = ACKEE_PAD_BUTTON_DPAD_LEFT, DPadRight = ACKEE_PAD_BUTTON_DPAD_RIGHT,
};

/// An analog axis: sticks from -1 to 1 with up and right positive, triggers from 0 to 1.
enum class PadAxis : std::uint32_t {
    LeftX = ACKEE_PAD_AXIS_LEFT_X, LeftY = ACKEE_PAD_AXIS_LEFT_Y,
    RightX = ACKEE_PAD_AXIS_RIGHT_X, RightY = ACKEE_PAD_AXIS_RIGHT_Y,
    LeftTrigger = ACKEE_PAD_AXIS_LEFT_TRIGGER, RightTrigger = ACKEE_PAD_AXIS_RIGHT_TRIGGER,
};

enum class PadStick : std::uint32_t {
    Left = ACKEE_PAD_STICK_LEFT,
    Right = ACKEE_PAD_STICK_RIGHT,
};

/// Whose labels a pad's buttons carry, for button prompts.
enum class PadFamily : std::uint32_t {
    /// Nobody recognised it; Xbox-style prompts suit most PC pads.
    Generic = ACKEE_PAD_FAMILY_GENERIC,
    /// An Xbox pad, anything XInput, and every pad Steam Input hands a game.
    Xbox = ACKEE_PAD_FAMILY_XBOX,
    PlayStation = ACKEE_PAD_FAMILY_PLAYSTATION,
    Nintendo = ACKEE_PAD_FAMILY_NINTENDO,
    /// A Steam Controller or the Steam Deck's own controls, through Steam Input (ABI 1.41).
    Steam = ACKEE_PAD_FAMILY_STEAM,
};

/// What the player last touched.
enum class InputDevice : std::uint32_t {
    KeyboardMouse = ACKEE_INPUT_DEVICE_KEYBOARD_MOUSE,
    Gamepad = ACKEE_INPUT_DEVICE_GAMEPAD,
    /// A finger on the screen (ABI 1.54).
    Touch = ACKEE_INPUT_DEVICE_TOUCH,
};

/// A touch gesture (ABI 1.54): what a `Gesture` is.
enum class GestureKind : std::uint32_t {
    Tap = ACKEE_GESTURE_TAP,
    /// The second tap of a pair; the first was a `Tap`.
    DoubleTap = ACKEE_GESTURE_DOUBLE_TAP,
    LongPress = ACKEE_GESTURE_LONG_PRESS,
    SwipeLeft = ACKEE_GESTURE_SWIPE_LEFT,
    SwipeRight = ACKEE_GESTURE_SWIPE_RIGHT,
    SwipeUp = ACKEE_GESTURE_SWIPE_UP,
    SwipeDown = ACKEE_GESTURE_SWIPE_DOWN,
    Pinch = ACKEE_GESTURE_PINCH,
    Rotate = ACKEE_GESTURE_ROTATE,
};

/// Which way up the device is held (ABI 1.54).
enum class Orientation : std::uint32_t {
    Portrait = ACKEE_ORIENTATION_PORTRAIT,
    PortraitUpsideDown = ACKEE_ORIENTATION_PORTRAIT_UPSIDE_DOWN,
    /// The top of the device on the left.
    LandscapeLeft = ACKEE_ORIENTATION_LANDSCAPE_LEFT,
    /// The top of the device on the right.
    LandscapeRight = ACKEE_ORIENTATION_LANDSCAPE_RIGHT,
};

/// The ways the game lets the device turn it (ABI 1.54).
enum class OrientationLock : std::uint32_t {
    Free = ACKEE_ORIENTATION_LOCK_FREE,
    Portrait = ACKEE_ORIENTATION_LOCK_PORTRAIT,
    Landscape = ACKEE_ORIENTATION_LOCK_LANDSCAPE,
};

/// A motion sensor of the device itself (ABI 1.54; a pad's are `pad_motion`'s).
enum class Sensor : std::uint32_t {
    /// In g, gravity included.
    Accelerometer = ACKEE_SENSOR_ACCELEROMETER,
    /// In radians a second.
    Gyroscope = ACKEE_SENSOR_GYROSCOPE,
};

/// A haptic a phone plays (ABI 1.54).
enum class Haptic : std::uint32_t {
    Light = ACKEE_HAPTIC_LIGHT,
    Medium = ACKEE_HAPTIC_MEDIUM,
    Heavy = ACKEE_HAPTIC_HEAVY,
    Success = ACKEE_HAPTIC_SUCCESS,
    Warning = ACKEE_HAPTIC_WARNING,
    Error = ACKEE_HAPTIC_ERROR,
    /// The tick of a picker moving.
    Selection = ACKEE_HAPTIC_SELECTION,
};

/// A permission a game can ask for (ABI 1.54). Its reason goes in `ackee.toml`'s `[permissions]`.
enum class Permission : std::uint32_t {
    Microphone = ACKEE_PERMISSION_MICROPHONE,
    Camera = ACKEE_PERMISSION_CAMERA,
    Notifications = ACKEE_PERMISSION_NOTIFICATIONS,
};

/// Where a permission stands (ABI 1.54).
enum class PermissionState : std::uint32_t {
    NotAsked = ACKEE_PERMISSION_NOT_ASKED,
    /// The prompt is up.
    Asking = ACKEE_PERMISSION_ASKING,
    Granted = ACKEE_PERMISSION_GRANTED,
    /// The player said no; they change their mind in the system's settings.
    Denied = ACKEE_PERMISSION_DENIED,
    /// Not the player's to give (parental controls, a managed device).
    Restricted = ACKEE_PERMISSION_RESTRICTED,
    /// The device has no such thing, or `[permissions]` gives no reason for it.
    Unavailable = ACKEE_PERMISSION_UNAVAILABLE,
};

/// What a product in the store is (ABI 1.54).
enum class ProductKind : std::uint32_t {
    /// Bought once and kept.
    NonConsumable = ACKEE_PRODUCT_NON_CONSUMABLE,
    /// Used up, and bought again and again.
    Consumable = ACKEE_PRODUCT_CONSUMABLE,
    /// Renews until cancelled.
    Subscription = ACKEE_PRODUCT_SUBSCRIPTION,
};

/// What the store said (ABI 1.54).
enum class PurchaseEventKind : std::uint32_t {
    /// A product the store sells, after `request_products`.
    Product = ACKEE_PURCHASE_PRODUCT,
    ProductsEnd = ACKEE_PURCHASE_PRODUCTS_END,
    /// Bought: grant it, then `finish_purchase`.
    Purchased = ACKEE_PURCHASE_PURCHASED,
    /// The player closed the store's sheet.
    Cancelled = ACKEE_PURCHASE_CANCELLED,
    /// Waiting on a parent's approval or a payment; it may be bought later.
    Pending = ACKEE_PURCHASE_PENDING,
    /// The store refused; `title` is why.
    Failed = ACKEE_PURCHASE_FAILED,
    /// There is no store, or it does not sell this.
    Unavailable = ACKEE_PURCHASE_UNAVAILABLE,
    /// A product the player owns, after `restore_purchases`.
    Restored = ACKEE_PURCHASE_RESTORED,
    RestoreEnd = ACKEE_PURCHASE_RESTORE_END,
};

/// Something the store said; what its kind has no use for is empty.
struct PurchaseEvent {
    PurchaseEventKind kind = PurchaseEventKind::Unavailable;
    ProductKind product_kind = ProductKind::NonConsumable;
    std::string product;
    /// A product's title, or why a purchase failed.
    std::string title;
    /// As the store writes it for the player: "$2.99".
    std::string price;
    /// For `finish_purchase`.
    std::string transaction;
};

/// Whether the app is in front (ABI 1.54).
enum class Lifecycle : std::uint32_t {
    Active = ACKEE_LIFECYCLE_ACTIVE,
    /// On screen and not taking input: pause the game.
    Inactive = ACKEE_LIFECYCLE_INACTIVE,
    /// Off screen.
    Background = ACKEE_LIFECYCLE_BACKGROUND,
};

/// Horizontal alignment of UI text relative to its position.
enum class Align : std::uint32_t {
    Left = ACKEE_ALIGN_LEFT,
    Center = ACKEE_ALIGN_CENTER,
    Right = ACKEE_ALIGN_RIGHT,
};

/// Width of a line of UI text in UI units (the UI font is monospace).
[[nodiscard]] constexpr float text_width(std::string_view text, float size) noexcept {
    std::size_t characters = 0;
    for (const char c : text) {
        // Count UTF-8 sequence starts, not continuation bytes.
        if ((static_cast<unsigned char>(c) & 0xC0) != 0x80) {
            ++characters;
        }
    }
    return static_cast<float>(characters) * 0.6021f * size;
}

/// Times a region in the engine's profiler until destroyed. See `Component::profile`.
class ProfileScope {
public:
    ProfileScope(const AckeeApi& api, void* host) noexcept : api_(&api), host_(host) {}
    ProfileScope(const ProfileScope&) = delete;
    ProfileScope& operator=(const ProfileScope&) = delete;
    ~ProfileScope() { api_->profile_end(host_); }

private:
    const AckeeApi* api_;
    void* host_;
};

enum class LogLevel : std::uint32_t {
    Trace = ACKEE_LOG_TRACE,
    Debug = ACKEE_LOG_DEBUG,
    Info = ACKEE_LOG_INFO,
    Warn = ACKEE_LOG_WARN,
    Error = ACKEE_LOG_ERROR,
};

namespace detail {

inline const AckeeApi*& api_storage() noexcept {
    static const AckeeApi* api = nullptr;
    return api;
}

} // namespace detail

/// Writes a message to the engine log. Safe to call anywhere once the module is loaded.
inline void log(LogLevel level, std::string_view message) noexcept {
    if (const AckeeApi* api = detail::api_storage()) {
        api->log(nullptr, static_cast<std::uint32_t>(level), message.data(), message.size());
    }
}

template <class... Args>
void log_info(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Info, std::format(fmt, std::forward<Args>(args)...));
}

template <class... Args>
void log_warn(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Warn, std::format(fmt, std::forward<Args>(args)...));
}

template <class... Args>
void log_error(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Error, std::format(fmt, std::forward<Args>(args)...));
}

} // namespace ackee
