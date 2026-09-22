//! ABI 1.15: the weather, the clock, the sun, the weather events of the step, and loops.
//!
//! Everything here moves the simulation rather than the renderer, so a `--simulate` run does
//! exactly what a windowed one does, and every one of these functions has the same name and
//! the same behaviour in the C++ SDK.
//!
//! A host older than ABI 1.15 has none of these calls in its table. Reading a function pointer
//! that is not there would be undefined, so each wrapper checks the host's minor version first
//! and answers `false`, zero or nothing — a module built against a newer SDK than the engine it
//! is loaded into degrades instead of crashing.

use ackee_script_api::*;

use crate::Context;

/// Rain or snow. A switch, not a dial: there is nothing between the two to walk through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Precipitation {
    #[default]
    Rain,
    Snow,
}

/// The whole weather: the ten fields that move, and the clock and place that do not.
///
/// One value rather than a call per field, because the weather moves together: a storm is
/// cloud, rain, wind and lightning arriving over the same two minutes. The way to change it is
/// to read it, change what the game cares about and set it back, so that the fields the game
/// said nothing about ask for what they already have:
///
/// ```ignore
/// let mut weather = ctx.weather().unwrap_or_default();
/// weather.cloud_cover = 1.0;
/// weather.wind_speed = 18.0;
/// ctx.set_weather(&weather, 120.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Weather {
    /// Local solar time in hours, 0 to 24. Snaps rather than easing.
    pub time_of_day: f32,
    /// Real seconds one game day takes; zero freezes the clock. Snaps.
    pub day_length: f32,
    /// Degrees north of the equator, negative south. Snaps.
    pub latitude: f32,
    /// Day of the year, 1 to 366. Snaps.
    pub date: u32,
    pub cloud_cover: f32,
    /// Which of the two falls. Snaps.
    pub precipitation: Precipitation,
    pub precipitation_intensity: f32,
    pub wetness: f32,
    pub snow_cover: f32,
    pub fog_density: f32,
    /// Degrees clockwise from north of where the wind blows *towards*.
    pub wind_direction: f32,
    /// The steady wind in metres a second, before the gust.
    pub wind_speed: f32,
    pub wind_gustiness: f32,
    /// Strikes a minute a storm is aiming for.
    pub lightning_rate: f32,
    /// Degrees Celsius, which is what decides whether snow settles or melts.
    pub temperature: f32,
}

impl Weather {
    fn from_abi(raw: &AckeeWeather) -> Self {
        Self {
            time_of_day: raw.time_of_day,
            day_length: raw.day_length,
            latitude: raw.latitude,
            date: raw.date,
            cloud_cover: raw.cloud_cover,
            precipitation: match raw.precipitation_kind {
                ACKEE_PRECIPITATION_SNOW => Precipitation::Snow,
                _ => Precipitation::Rain,
            },
            precipitation_intensity: raw.precipitation_intensity,
            wetness: raw.wetness,
            snow_cover: raw.snow_cover,
            fog_density: raw.fog_density,
            wind_direction: raw.wind_direction,
            wind_speed: raw.wind_speed,
            wind_gustiness: raw.wind_gustiness,
            lightning_rate: raw.lightning_rate,
            temperature: raw.temperature,
        }
    }

    fn to_abi(self) -> AckeeWeather {
        AckeeWeather {
            time_of_day: self.time_of_day,
            day_length: self.day_length,
            latitude: self.latitude,
            date: self.date,
            cloud_cover: self.cloud_cover,
            precipitation_kind: match self.precipitation {
                Precipitation::Rain => ACKEE_PRECIPITATION_RAIN,
                Precipitation::Snow => ACKEE_PRECIPITATION_SNOW,
            },
            precipitation_intensity: self.precipitation_intensity,
            wetness: self.wetness,
            snow_cover: self.snow_cover,
            fog_density: self.fog_density,
            wind_direction: self.wind_direction,
            wind_speed: self.wind_speed,
            wind_gustiness: self.wind_gustiness,
            lightning_rate: self.lightning_rate,
            temperature: self.temperature,
            _reserved: [0; 5],
        }
    }
}

/// One thing the weather did this fixed step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WeatherEvent {
    /// What the weather is being asked for changed — a target set, a preset applied, the clock
    /// moved. Raised on the edge, not every tick.
    Changed,
    /// A bolt came down.
    Lightning {
        /// Where it struck, in world space.
        position: glam::Vec3,
        /// Metres from the active camera, which is where the thunder is heard from. A
        /// component that wants the distance from its own entity takes it from `position`.
        distance: f32,
        /// The fixed tick the weather decided on it, which on a client replaying a bolt late
        /// is the server's tick rather than the one it flashed on.
        tick: u64,
    },
}

/// A loop started with [`Context::play_loop`]. Zero means the loop was not started, and is a
/// handle nothing will ever answer to, so passing it on is harmless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sound(pub u32);

impl Sound {
    /// Whether the loop was started.
    pub fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// The weather, the clock and looping sounds, which are one thing for the whole world
/// (ABI 1.15).
impl Context<'_> {
    /// Whether the host is new enough for the calls below. A module built against a newer SDK
    /// than the engine it runs in must not read function pointers the host's table has not
    /// got, so every wrapper asks this first.
    fn has_weather(&self) -> bool {
        self.api().abi_minor >= ACKEE_WEATHER_MINOR
    }

    /// The weather in force: the values this tick, not the targets. `None` in a scene with no
    /// weather (`environment.weather` absent), which is the same answer a game should act on
    /// either way — nothing is raining.
    pub fn weather(&self) -> Option<Weather> {
        if !self.has_weather() {
            return None;
        }
        let mut out = AckeeWeather::default();
        // SAFETY: the output is writable.
        let ok = unsafe { (self.api().weather_get)(self.raw.host, &mut out) };
        ok.then(|| Weather::from_abi(&out))
    }

    /// Sends the weather towards `targets` over `seconds`, every field at once; zero snaps.
    /// The clock, the latitude and the date are not weather but where and when the scene is,
    /// so they snap whatever `seconds` says.
    ///
    /// **Authority only.** A client gets `false` and a warning in the log: the server owns the
    /// weather, and a client that set its own would be corrected by the next message a second
    /// later. Gameplay that wants weather from a client asks the server through an RPC. Also
    /// false in a scene with no weather and for any field that is not finite, in which case
    /// nothing at all is set rather than half of it.
    pub fn set_weather(&mut self, targets: &Weather, seconds: f32) -> bool {
        if !self.has_weather() {
            return false;
        }
        let raw = targets.to_abi();
        // SAFETY: the pointer is to a local that outlives the call.
        unsafe { (self.api().weather_set)(self.raw.host, &raw, seconds) }
    }

    /// Applies a `*.weather.ron` preset by name (`"storm"`, `"blizzard"`) over `seconds`,
    /// which sends the fields it names towards its values and blends its look in over the same
    /// time. Fields the preset does not name are left alone.
    ///
    /// Authority only, on the same terms as [`Context::set_weather`]; also false for a preset
    /// that will not load, which is logged.
    pub fn set_weather_preset(&mut self, name: &str, seconds: f32) -> bool {
        if !self.has_weather() {
            return false;
        }
        // SAFETY: `name` is valid for its length.
        unsafe {
            (self.api().weather_set_preset)(
                self.raw.host,
                name.as_ptr().cast(),
                name.len(),
                seconds,
            )
        }
    }

    /// Local solar time in hours, 0 to 24; zero in a scene with no weather.
    pub fn time_of_day(&self) -> f32 {
        if !self.has_weather() {
            return 0.0;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().time_of_day_get)(self.raw.host) }
    }

    /// Moves the clock, wrapping anything outside the day. The time of day cuts rather than
    /// eases. Authority only, on the same terms as [`Context::set_weather`].
    pub fn set_time_of_day(&mut self, hours: f32) -> bool {
        if !self.has_weather() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().time_of_day_set)(self.raw.host, hours) }
    }

    /// A unit vector from the ground towards the sun, where the clock, the latitude and the
    /// date put it. Its `y` is negative below the horizon, which is how to tell night from day
    /// without a second call. Zero in a scene with no weather.
    pub fn sun_direction(&self) -> glam::Vec3 {
        if !self.has_weather() {
            return glam::Vec3::ZERO;
        }
        let mut out = AckeeVec3::default();
        // SAFETY: the output is writable.
        let ok = unsafe { (self.api().sun_direction)(self.raw.host, &mut out) };
        match ok {
            true => glam::Vec3::new(out.x, out.y, out.z),
            false => glam::Vec3::ZERO,
        }
    }

    /// This fixed step's weather events, in the order they were raised.
    ///
    /// They are **polled**, not delivered to a callback, for the reasons the clip events are
    /// (see [`Context::animation_events`]) and for one more: the weather happens to the world
    /// rather than to an entity, so there is no entity to call a callback on. Reading takes
    /// nothing away — the list stands for the whole fixed step, whatever reads it — so every
    /// component that polls sees the same events. Gameplay's fixed tick runs before the
    /// weather of that same step, so `on_fixed_tick` sees the step before's events.
    ///
    /// ```ignore
    /// for event in ctx.weather_events() {
    ///     if let WeatherEvent::Lightning { distance, .. } = event {
    ///         self.jumped = distance < 200.0;
    ///     }
    /// }
    /// ```
    pub fn weather_events(&self) -> Vec<WeatherEvent> {
        if !self.has_weather() {
            return Vec::new();
        }
        // SAFETY: no pointers.
        let count = unsafe { (self.api().weather_event_count)(self.raw.host) };
        (0..count)
            .filter_map(|index| {
                let mut out = AckeeWeatherEvent::default();
                // SAFETY: the output is writable.
                let ok = unsafe { (self.api().weather_event)(self.raw.host, index, &mut out) };
                if !ok {
                    return None;
                }
                Some(match out.kind {
                    ACKEE_WEATHER_EVENT_LIGHTNING => WeatherEvent::Lightning {
                        position: glam::Vec3::new(out.position.x, out.position.y, out.position.z),
                        distance: out.distance,
                        tick: out.tick,
                    },
                    _ => WeatherEvent::Changed,
                })
            })
            .collect()
    }

    /// Whether a bolt came down this step, and how far away the nearest one was.
    ///
    /// What a component that only wants to flinch asks, rather than walking the list itself.
    pub fn lightning_struck(&self) -> Option<f32> {
        self.weather_events()
            .into_iter()
            .filter_map(|event| match event {
                WeatherEvent::Lightning { distance, .. } => Some(distance),
                WeatherEvent::Changed => None,
            })
            .min_by(f32::total_cmp)
    }

    /// Whether the weather was asked for something different this step — what a HUD that shows
    /// the forecast redraws on.
    pub fn weather_changed(&self) -> bool {
        self.weather_events()
            .iter()
            .any(|event| matches!(event, WeatherEvent::Changed))
    }

    /// Starts a looping sound on the effects bus at `volume`, and hands back the handle to
    /// change it with. `path` is relative to the asset directory, as a one-shot's is.
    ///
    /// The loop starts at the end of the frame, with every other audio change and in the order
    /// they were asked for; the handle comes back at once, so the next line can fade what this
    /// one started. Loops, their volumes and their stops are all recorded in the game report.
    pub fn play_loop(&mut self, path: &str, volume: f32) -> Sound {
        if !self.has_weather() {
            return Sound(0);
        }
        // SAFETY: `path` is valid for its length.
        let handle = unsafe {
            (self.api().sound_play_loop)(self.raw.host, path.as_ptr().cast(), path.len(), volume)
        };
        Sound(handle)
    }

    /// Sets a loop's volume at once. A handle that names no loop is ignored.
    pub fn set_loop_volume(&mut self, sound: Sound, volume: f32) {
        if !self.has_weather() {
            return;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().sound_set_volume)(self.raw.host, sound.0, volume) };
    }

    /// Stops a loop, fading out over `seconds` first (zero stops at once). A handle that names
    /// no loop is ignored, so stopping twice is safe.
    pub fn stop_loop(&mut self, sound: Sound, seconds: f32) {
        if !self.has_weather() {
            return;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().sound_stop)(self.raw.host, sound.0, seconds) };
    }
}
