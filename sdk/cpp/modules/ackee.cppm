// Ackee C++ SDK — C++20 named module `ackee`.
//
//     import ackee;
//     #include <ackee/macros.hpp>   // modules cannot export macros
//
// The SDK headers are included in the global module fragment and their
// declarations are re-exported, so `#include <ackee/ackee.hpp>` and
// `import ackee;` expose the same entities and can be mixed in one program.
module;

// ease.hpp and mathf.hpp leave out their GCC optimize pragmas here (see either header).
#define ACKEE_BUILDING_MODULE
#include <ackee/core.hpp>
#include <ackee/data.hpp>
#include <ackee/mathf.hpp>
#include <ackee/strings.hpp>

export module ackee;

export namespace ackee {
using ackee::api_version;
using ackee::ApiVersion;
using ackee::sdk_version;

using ackee::Color;
using ackee::Mat4;
using ackee::Quat;
using ackee::Rect;
using ackee::Transform;
using ackee::Vec2;
using ackee::Vec3;
using ackee::Vec4;

using ackee::Align;
using ackee::Component;
using ackee::ComponentType;
using ackee::Entity;
using ackee::Key;
using ackee::log;
using ackee::log_error;
using ackee::log_info;
using ackee::log_warn;
using ackee::LogLevel;
using ackee::MouseButton;
using ackee::ProfileScope;
using ackee::text_width;
using ackee::Property;
using ackee::PropertyValue;
using ackee::TransformRef;

// Characters (ABI 1.14).
using ackee::AnimationEvent;
using ackee::AnimationParameter;
using ackee::SocketTransform;
// Feet that stay put (ABI 1.24).
using ackee::FootFeatures;
using ackee::FootState;

// The weather, the clock and looping sounds (ABI 1.15).
using ackee::Precipitation;
using ackee::Sound;
using ackee::Weather;
using ackee::WeatherEvent;
using ackee::WeatherEventKind;

// Reverb on a bus (ABI 1.19).
using ackee::Bus;
using ackee::Reverb;
using ackee::reverb_presets;

// Consent to crash reports and telemetry (ABI 1.21).
using ackee::Consent;
using ackee::Sharing;

// Preloading (ABI 1.23).
using ackee::AssetState;
// The wall clock (ABI 1.53).
using ackee::Clock;
using ackee::DateTime;
using ackee::asset_done;
// Touch and the phone as a platform (ABI 1.54).
using ackee::Gesture;
using ackee::GestureKind;
using ackee::Haptic;
using ackee::Insets;
using ackee::Lifecycle;
using ackee::Orientation;
using ackee::OrientationLock;
using ackee::Permission;
using ackee::PermissionState;
using ackee::Sensor;
using ackee::Touch;
// A scope's lens (ABI 1.55).
using ackee::ScopeView;
using ackee::ThermalView;
// A game's own web server (ABI 1.56).
using ackee::HttpPoll;
using ackee::HttpResponse;
using ackee::RequestId;
using ackee::WebState;
using ackee::WebTicket;

// Positional sounds, fonts and debug lines (ABI 1.22), and easing.
using ackee::Ease;
using ackee::Font;
using ackee::Rolloff;
using ackee::Spatial;
namespace ease {
using ackee::ease::all;
using ackee::ease::apply;
using ackee::ease::back_in;
using ackee::ease::back_in_out;
using ackee::ease::back_out;
using ackee::ease::bounce_in;
using ackee::ease::bounce_in_out;
using ackee::ease::bounce_out;
using ackee::ease::clamp01;
using ackee::ease::cubic_in;
using ackee::ease::cubic_in_out;
using ackee::ease::cubic_out;
using ackee::ease::fingerprint;
using ackee::ease::fingerprint_value;
using ackee::ease::lerp;
using ackee::ease::quad_in;
using ackee::ease::quad_in_out;
using ackee::ease::quad_out;
using ackee::ease::quart_in;
using ackee::ease::quart_in_out;
using ackee::ease::quart_out;
using ackee::ease::quint_in;
using ackee::ease::quint_in_out;
using ackee::ease::quint_out;
using ackee::ease::smootherstep;
using ackee::ease::smoothstep;
} // namespace ease
namespace mathf {
using ackee::mathf::angle;
using ackee::mathf::clamp_length;
using ackee::mathf::clamp01;
using ackee::mathf::exp;
using ackee::mathf::fingerprint;
using ackee::mathf::fingerprint_value;
using ackee::mathf::forward;
using ackee::mathf::frac;
using ackee::mathf::in_range;
using ackee::mathf::interp_alpha;
using ackee::mathf::interp_to;
using ackee::mathf::log;
using ackee::mathf::log2;
using ackee::mathf::map_range;
using ackee::mathf::map_range_clamped;
using ackee::mathf::nearly_equal;
using ackee::mathf::project;
using ackee::mathf::project_on_plane;
using ackee::mathf::quat_from_euler;
using ackee::mathf::quat_to_euler;
using ackee::mathf::reflect;
using ackee::mathf::right;
using ackee::mathf::rotate;
using ackee::mathf::rotate_around;
using ackee::mathf::sign;
using ackee::mathf::sign_i32;
using ackee::mathf::smooth_step;
using ackee::mathf::step;
using ackee::mathf::Stream;
using ackee::mathf::up;
using ackee::mathf::wrap;
} // namespace mathf
namespace strings {
using ackee::strings::compare;
using ackee::strings::ends_with;
using ackee::strings::find;
using ackee::strings::fingerprint;
using ackee::strings::fingerprint_value;
using ackee::strings::format;
using ackee::strings::is_decimal;
using ackee::strings::is_space;
using ackee::strings::join;
using ackee::strings::length;
using ackee::strings::lower;
using ackee::strings::parse_float;
using ackee::strings::parse_int;
using ackee::strings::replace;
using ackee::strings::split;
using ackee::strings::starts_with;
using ackee::strings::substring;
using ackee::strings::trim;
using ackee::strings::upper;
} // namespace strings

// The window's mode and the monitors (ABI 1.20).
using ackee::DisplayMode;
using ackee::Monitor;
using ackee::WindowMode;
using ackee::WindowState;

// Navigation (ABI 1.18).
using ackee::NavAgent;
using ackee::NavHit;
using ackee::NavLink;
using ackee::NavLinkInfo;
using ackee::NavLinkKind;
using ackee::NavPath;
using ackee::NavPoint;

// Gamepads (ABI 1.17).
using ackee::InputDevice;
using ackee::Pad;
using ackee::PadAxis;
using ackee::PadButton;
using ackee::PadFamily;
using ackee::PadStick;

// Physics (ABI 1.5), ragdolls (ABI 1.6), networking (ABI 1.7) and terrain (ABI 1.8).
using ackee::JointAxis;
using ackee::net_server;
using ackee::NetMode;
using ackee::LayerMask;
using ackee::RagdollMode;
using ackee::RagdollState;
using ackee::Shape;
using ackee::ShapeHit;
using ackee::TerrainLayer;
using ackee::TerrainTree;
using ackee::NetState;

// Gameplay frameworks, local players, connections, destruction, crowds, synths and reactivity
// (ABI 1.37 to 1.48).
using ackee::CellKind;
using ackee::ConnectionEvent;
using ackee::CrowdAgent;
using ackee::CrowdMember;
using ackee::DestructibleState;
using ackee::Observe;
using ackee::PadCapabilities;
using ackee::PadMotion;
using ackee::PlayerEvent;
using ackee::PlayerInfo;
using ackee::SmartSlot;
using ackee::SynthHandle;
using ackee::TableCell;
using ackee::TalkMode;
using ackee::TriggerEffect;
using ackee::WorldOrigin;

// The equalisers, an action's bindings, widgets for a screen reader, crowds' bands and impostors
// (ABI 1.49).
using ackee::AccessRole;
using ackee::CrowdBands;
using ackee::EqBand;
using ackee::Impostor;
using ackee::InputBinding;
using ackee::Wheel;

// A 2D skeleton's events, the streaming grid's cells, a data channel's counts, the IME's
// composition, styled text, leaderboard rows and lobby search, console variables, game rules,
// a sound's shape, a curve's rolloff and a frame on a spline (ABI 1.51).
using ackee::AbilityActivation;
using ackee::AbilityBlocked;
using ackee::AbilityCue;
using ackee::CameraBlend;
using ackee::CameraModifier;
using ackee::CameraShake;
using ackee::ChannelStats;
using ackee::Composition;
using ackee::CvarDef;
using ackee::CvarKind;
using ackee::GridCell;
using ackee::LeaderboardEntry;
using ackee::LobbyComparison;
using ackee::LobbyDistance;
using ackee::LobbyFilter;
using ackee::LobbyListing;
using ackee::LobbyQuery;
using ackee::MatchPhase;
using ackee::MatchPlayer;
using ackee::PersistValue;
using ackee::Record;
using ackee::RecordField;
using ackee::RecordValue;
using ackee::ReplayState;
using ackee::rolloff_curve;
using ackee::ScoreRange;
using ackee::Skeleton2dEvent;
using ackee::Skeleton2dEventKind;
using ackee::SoundShape;
using ackee::SplineFrame;
using ackee::TextStyle;
using ackee::MatchState;
using ackee::CellXZ;
using ackee::ProceduralCell;
using ackee::FieldOverride;
using ackee::CineControl;
using ackee::LayoutHandle;

// The window's low latency mode and its latency figures (ABI 1.51, NVIDIA Reflex).
using ackee::DriverLatency;
using ackee::latency_technology_name;
using ackee::LatencyReport;
using ackee::LatencyTechnology;
using ackee::LowLatencyMode;

// Reflection v2.
using ackee::Array;
using ackee::AssetPath;
using ackee::EnumTraits;
using ackee::String;
using ackee::Value;

// Property options.
using ackee::category;
using ackee::hidden;
using ackee::notify;
using ackee::quantize;
using ackee::range;
using ackee::read_only;
using ackee::replicated;
using ackee::save_game;
using ackee::step;
using ackee::tooltip;
using ackee::transient;

// Function and event options.
using ackee::client;
using ackee::graph;
using ackee::multicast;
using ackee::param;
using ackee::params;
using ackee::pure;
using ackee::reliable;
using ackee::server;

// Data components, module resources and systems (ABI 1.52).
using ackee::Added;
using ackee::after;
using ackee::before;
using ackee::Changed;
using ackee::Commands;
using ackee::CrowdAgentData;
using ackee::fixed_update;
using ackee::GlobalTransformData;
using ackee::main_thread;
using ackee::Marked;
using ackee::Mut;
using ackee::parallel_system;
using ackee::ParentData;
using ackee::post_update;
using ackee::pre_update;
using ackee::predicted;
using ackee::Query;
using ackee::Read;
using ackee::Res;
using ackee::ResMut;
using ackee::Resource;
using ackee::ResourceTraits;
using ackee::Run;
using ackee::Spawnable;
using ackee::SystemCtx;
using ackee::Term;
using ackee::TermTraits;
using ackee::TransformData;
using ackee::update;
using ackee::With;
using ackee::Without;
using ackee::Write;

// Used by the macros in <ackee/macros.hpp>.
namespace detail {
using ackee::detail::DataFieldRegistrar;
using ackee::detail::DataRegistrar;
using ackee::detail::field_options_of;
using ackee::detail::FieldCollector;
using ackee::detail::system_options;
using ackee::detail::SystemRegistrar;
using ackee::detail::unqualified;
using ackee::detail::event_params;
using ackee::detail::EventList;
using ackee::detail::field_meta;
using ackee::detail::FixedString;
using ackee::detail::function_options;
using ackee::detail::FunctionList;
using ackee::detail::make_event;
using ackee::detail::make_function;
using ackee::detail::Registrar;
} // namespace detail
} // namespace ackee
