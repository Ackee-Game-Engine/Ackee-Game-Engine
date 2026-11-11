//! The weather in networked play: the server owns it, the clients converge on it.
//!
//! # Why the whole state, and why so rarely
//!
//! Everything else on the wire is a diff on a tick: snapshots carry what changed since the
//! baseline a client acknowledged. The weather is the opposite shape of problem. It is one
//! small state that every machine can advance for itself — the clock is arithmetic, the
//! transitions are arithmetic, the gust is a hash of the seed and the tick — so a client does
//! not need to be told what it is doing between one message and the next. What it needs is to
//! be told when gameplay *decided* something, because a decision cannot be derived.
//!
//! So the message is the whole state, sent when the server's [`Weather::changes`] moves (a
//! target set, a preset applied, the clock scrubbed), once a second otherwise as a safety net
//! against a lost message, and immediately to a client that has just been welcomed so that one
//! joining mid-storm is in the storm on its first frame. It is a couple of hundred bytes on the
//! reliable ordered channel, which at 1 Hz is a rounding error beside one snapshot.
//!
//! The whole state rather than a delta because there is no baseline to diff against: the
//! weather is not acknowledged per client, and a delta that missed would leave a client wrong
//! until the next decision, which could be minutes. Sending everything makes every message a
//! complete correction and makes the once-a-second beat the whole recovery mechanism.
//!
//! # Bolts
//!
//! A bolt is the one thing the simulation draws rather than derives, so a client's
//! [`Weather`] has no authority and draws none ([`Weather::has_authority`]). The server's
//! bolts travel in the message with their seed, and every machine builds the same forked
//! shape from the same seed without any geometry going over the wire.
//!
//! A bolt also carries the tick it was scheduled on, and on a lossy link a message routinely
//! arrives after the client has simulated that tick. It is fired late rather than dropped
//! (see [`Weather::receive_strike`]): a flash a sixth of a second after the server's is a
//! flash both players saw, and the alternative is a bolt on one machine and none on the
//! other. The tick travelling with it keeps the thunder's delay and the report honest about
//! *when* it was decided.
//!
//! # What is not checked
//!
//! The join handshake refuses a client whose terrain hash differs, because the two would walk
//! on different ground. The weather is deliberately not part of any hash: a client that loaded
//! the scene an hour after the server did has an hour-old weather, and the right answer is to
//! send it the current one, not to refuse it. Convergence, not agreement up front.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_net::{Channel, PeerId, wire};
use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};

use crate::weather::{
    LightningStrike, PrecipitationKind, Transition, WEATHER_FIELDS, Weather, WeatherState,
};

use super::{ClientSession, ServerSession, send};

/// Bolts one message may carry.
///
/// At most one is drawn a tick, and the longest a message ever waits is the once-a-second
/// beat, so sixty is the true ceiling; a storm that struck on more than a third of the ticks
/// in a second would be a strobe rather than weather. The cap is here so that a server whose
/// `lightning_rate` has been set to something absurd sends a message that still fits
/// [`wire::max_from_server`] rather than one its own clients reject.
const MAX_STRIKES: usize = 32;
/// The most storm cells a message carries.
const MAX_STORMS: usize = 32;

/// Bytes a preset name may take on the wire. A name is a file stem (`storm`, `blizzard`).
const MAX_PRESET_BYTES: usize = 128;

/// What the server owes its clients, and when.
///
/// It lives on the [`ServerSession`] rather than on the [`Weather`] because it is about this
/// session's clients: a standalone game that later starts serving should not find a dirty flag
/// left over from before anyone was listening.
#[derive(Debug, Default)]
pub(super) struct WeatherSync {
    /// The change counter as of the last tick looked at, to notice a transition.
    seen_changes: Option<u64>,
    /// The tick the last message went out on.
    sent_tick: Option<u64>,
    /// Bolts scheduled since then. A frame may run several fixed steps, and each clears the
    /// one before's strikes, so they are collected as they happen rather than read off the
    /// state when the frame ends.
    strikes: Vec<LightningStrike>,
    /// Gameplay asked for something since the last message went out.
    dirty: bool,
}

impl WeatherSync {
    /// Whether a message is due this tick.
    fn due(&self, tick: u64, tick_rate: u32) -> bool {
        let beat = u64::from(tick_rate.max(1));
        self.dirty
            || !self.strikes.is_empty()
            || self
                .sent_tick
                .is_none_or(|sent| tick.saturating_sub(sent) >= beat)
    }
}

/// Server, at the end of every fixed step: collects the step's bolts and notices a transition.
///
/// Reading them here rather than when the frame is sent is the point: `Weather::strikes` holds
/// one tick's worth and the next tick clears it, so a frame that ran three fixed steps would
/// otherwise send only the last one's.
pub(super) fn capture(world: &mut World, session: &mut ServerSession) {
    let Some(weather) = world.resource::<Weather>() else {
        return;
    };
    let sync = &mut session.weather;
    let changes = weather.changes();
    if sync.seen_changes.is_some_and(|seen| seen != changes) {
        sync.dirty = true;
    }
    sync.seen_changes = Some(changes);
    for &strike in &weather.strikes {
        if sync.strikes.len() < MAX_STRIKES {
            sync.strikes.push(strike);
        }
    }
}

/// The state as a message.
fn encode(state: &WeatherState) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(u64::from(wire::WEATHER), 8);
    writer.write_varint(state.tick);
    writer.write_f32(state.time_of_day);
    writer.write_f32(state.day_length);
    writer.write_bool(state.advance_time);
    writer.write_f32(state.latitude);
    writer.write_varint(u64::from(state.date));
    writer.write_bits(u64::from(state.precipitation_kind.index()), 3);
    writer.write_varint(state.changes);
    // Every field, in the order `WEATHER_FIELDS` fixes, which is the order the hash uses: a
    // reshuffle there is a wire change here, and both are already not free to make.
    for transition in &state.fields {
        writer.write_f32(transition.current());
        writer.write_f32(transition.start());
        writer.write_f32(transition.target());
        writer.write_f32(transition.elapsed());
        writer.write_f32(transition.duration());
    }
    let preset = state.preset.as_deref().unwrap_or("");
    let preset = &preset[..preset.len().min(MAX_PRESET_BYTES)];
    writer.write_bytes(preset.as_bytes());
    let strikes = &state.strikes[..state.strikes.len().min(MAX_STRIKES)];
    writer.write_varint(strikes.len() as u64);
    for strike in strikes {
        writer.write_varint(strike.tick);
        for value in strike.position.to_array() {
            writer.write_f32(value);
        }
        writer.write_bits(strike.seed, 64);
    }
    writer.write_f32(state.humidity);
    let storms = &state.storms[..state.storms.len().min(MAX_STORMS)];
    writer.write_varint(storms.len() as u64);
    for storm in storms {
        writer.write_varint(storm.id);
        let d = &storm.desc;
        for value in [
            storm.position[0],
            storm.position[1],
            storm.age,
            d.radius,
            d.precipitation,
            d.lightning_rate,
            d.wind,
            d.grow,
            d.hold,
            d.decay,
            d.drift,
            d.chill,
        ] {
            writer.write_f32(value);
        }
    }
    // The forecast's progress (Phase 53b): a flag, then where it stands.
    writer.write_bool(state.forecast.is_some());
    if let Some(progress) = &state.forecast {
        writer.write_bits(progress.hours.to_bits(), 64);
        writer.write_varint(progress.entries_done as u64);
        writer.write_varint(progress.storms_done as u64);
        writer.write_varint(progress.cycle);
        writer.write_bool(progress.slot.is_some());
        writer.write_varint(progress.slot.unwrap_or(0));
    }
    writer.finish()
}

/// A weather message: `None` for another kind of message.
pub(super) fn decode(bytes: &[u8]) -> Option<Result<WeatherState, DecodeError>> {
    if wire::kind(bytes) != Some(wire::WEATHER) {
        return None;
    }
    let mut reader = BitReader::new(bytes);
    Some((|| {
        reader.read_bits(8)?;
        let tick = reader.read_varint()?;
        let time_of_day = reader.read_f32()?;
        let day_length = reader.read_f32()?;
        let advance_time = reader.read_bool()?;
        let latitude = reader.read_f32()?;
        let date = u32::try_from(reader.read_varint()?)
            .map_err(|_| DecodeError::Invalid("a date out of range"))?;
        let precipitation_kind = PrecipitationKind::from_index(reader.read_bits(3)? as u8);
        let changes = reader.read_varint()?;
        let mut fields = [Transition::default(); WEATHER_FIELDS.len()];
        for slot in &mut fields {
            let current = reader.read_f32()?;
            let start = reader.read_f32()?;
            let target = reader.read_f32()?;
            let elapsed = reader.read_f32()?;
            let duration = reader.read_f32()?;
            // `restore` settles anything that is not a finite walk in flight, so a message
            // with a NaN in it leaves a usable state rather than poisoning every later tick.
            *slot = Transition::restore(current, start, target, elapsed, duration);
        }
        let preset = String::from_utf8(reader.read_bytes()?)
            .map_err(|_| DecodeError::Invalid("a preset name that is not UTF-8"))?;
        let count = usize::try_from(reader.read_varint()?)
            .map_err(|_| DecodeError::Invalid("too many strikes"))?;
        if count > MAX_STRIKES {
            return Err(DecodeError::Invalid("too many strikes"));
        }
        let mut strikes = Vec::with_capacity(count);
        for _ in 0..count {
            let tick = reader.read_varint()?;
            let position = Vec3::new(reader.read_f32()?, reader.read_f32()?, reader.read_f32()?);
            let seed = reader.read_bits(64)?;
            if !position.is_finite() {
                return Err(DecodeError::Invalid(
                    "a bolt at a position that is not finite",
                ));
            }
            strikes.push(LightningStrike {
                tick,
                position,
                seed,
            });
        }
        let humidity = reader.read_f32()?;
        let count = usize::try_from(reader.read_varint()?)
            .map_err(|_| DecodeError::Invalid("too many storms"))?;
        if count > MAX_STORMS {
            return Err(DecodeError::Invalid("too many storms"));
        }
        let mut storms = Vec::with_capacity(count);
        for _ in 0..count {
            let id = reader.read_varint()?;
            let mut v = [0.0f32; 12];
            for value in &mut v {
                *value = reader.read_f32()?;
            }
            if v.iter().any(|x| !x.is_finite()) {
                return Err(DecodeError::Invalid(
                    "a storm with a number that is not finite",
                ));
            }
            storms.push(crate::weather_map::StormCell {
                id,
                position: [v[0], v[1]],
                age: v[2],
                desc: ackee_scene::weather_map::StormCellDesc {
                    radius: v[3],
                    precipitation: v[4],
                    lightning_rate: v[5],
                    wind: v[6],
                    grow: v[7],
                    hold: v[8],
                    decay: v[9],
                    drift: v[10],
                    chill: v[11],
                },
            });
        }
        let forecast = if reader.read_bool()? {
            let hours = f64::from_bits(reader.read_bits(64)?);
            let entries_done = usize::try_from(reader.read_varint()?)
                .map_err(|_| DecodeError::Invalid("a forecast entry out of range"))?;
            let storms_done = usize::try_from(reader.read_varint()?)
                .map_err(|_| DecodeError::Invalid("a forecast storm out of range"))?;
            let cycle = reader.read_varint()?;
            let has_slot = reader.read_bool()?;
            let slot = reader.read_varint()?;
            if !hours.is_finite() {
                return Err(DecodeError::Invalid("a forecast hour that is not finite"));
            }
            Some(crate::weather_map::ForecastProgress {
                hours,
                entries_done,
                storms_done,
                cycle,
                slot: has_slot.then_some(slot),
            })
        } else {
            None
        };
        if !humidity.is_finite() {
            return Err(DecodeError::Invalid("a humidity that is not finite"));
        }
        if !time_of_day.is_finite() || !day_length.is_finite() || !latitude.is_finite() {
            return Err(DecodeError::Invalid(
                "a clock with a number that is not finite",
            ));
        }
        Ok(WeatherState {
            tick,
            time_of_day,
            day_length,
            advance_time,
            latitude,
            date,
            precipitation_kind,
            changes,
            fields,
            preset: (!preset.is_empty()).then_some(preset),
            strikes,
            storms,
            humidity,
            forecast,
        })
    })())
}

/// The state to send, with the bolts collected since the last message in place of the ones the
/// current tick happens to hold.
fn outgoing(world: &World, sync: &WeatherSync) -> Option<WeatherState> {
    let mut state = full_state(world)?;
    state.strikes.clone_from(&sync.strikes);
    Some(state)
}

/// The weather and the map's movers, as the wire carries them.
fn full_state(world: &World) -> Option<WeatherState> {
    let mut state = world.resource::<Weather>()?.state();
    if let Some(map) = world.resource::<crate::weather_map::WeatherMap>() {
        state.storms.clone_from(&map.storms);
        state.humidity = map.humidity;
        state.forecast = map
            .forecast
            .as_ref()
            .map(crate::weather_map::ForecastState::progress);
    }
    Some(state)
}

/// Server, after this frame's snapshots: sends the weather to every client if one is due.
///
/// A scene without weather sends nothing at all, so a game that has none is byte for byte the
/// networked game it was before this existed.
pub(super) fn send_if_due(world: &mut World, session: &mut ServerSession) {
    let tick = session.session.tick();
    let tick_rate = session.session.config().tick_rate;
    if !session.weather.due(tick, tick_rate) {
        return;
    }
    let Some(state) = outgoing(world, &session.weather) else {
        return;
    };
    let bytes = encode(&state);
    for peer in session.session.clients() {
        send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
        session.stats.weather_messages += 1;
    }
    session.record_reliable(Channel::ReliableOrdered, &bytes);
    session.weather.dirty = false;
    session.weather.strikes.clear();
    session.weather.sent_tick = Some(tick);
}

/// Server: the current weather to clients that have just been welcomed, so a client joining
/// mid-storm is in the storm on its first frame rather than a second later.
///
/// No bolts: the ones the server has collected belong to the clients that were there when they
/// struck, and a newcomer flashing for a bolt it never saw the build-up to is worse than
/// missing it.
pub(super) fn send_to_joined(world: &World, session: &mut ServerSession, joined: &[PeerId]) {
    let Some(bytes) = joined_message(world) else {
        return;
    };
    for &peer in joined {
        send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
        session.stats.weather_messages += 1;
    }
}

/// The weather message a client that has just been welcomed is sent, if the world has weather.
pub(super) fn joined_message(world: &World) -> Option<Vec<u8>> {
    let mut state = full_state(world)?;
    state.strikes.clear();
    Some(encode(&state))
}

/// Client: takes the server's weather.
pub(super) fn apply(world: &mut World, session: &mut ClientSession, bytes: &[u8]) {
    let state = match decode(bytes) {
        Some(Ok(state)) => state,
        Some(Err(error)) => {
            ackee_core::log::warn!(%error, "bad weather message");
            return;
        }
        None => return,
    };
    if world.resource::<Weather>().is_none() {
        // The server has weather and this scene does not. Nothing to apply it to, and nothing
        // to say about it beyond the once: the two are playing different levels of the same
        // game, which the terrain hash already refuses where it matters.
        return;
    }
    // A preset the state names but this machine has not taken yet brings a look with it, which
    // lives in the client's own `*.weather.ron` rather than on the wire.
    let taking = state.preset.clone().filter(|name| {
        world
            .resource::<Weather>()
            .is_some_and(|w| w.preset_name() != Some(name))
    });
    if let Some(name) = taking {
        let root = world
            .resource::<crate::game::GameAssets>()
            .map(|assets| assets.root.clone())
            .unwrap_or_default();
        match ackee_scene::weather::load_preset(&root, &name) {
            Ok(preset) => {
                if let Some(weather) = world.resource_mut::<Weather>() {
                    weather.apply_preset_look(&preset);
                }
            }
            Err(error) => {
                ackee_core::log::warn!(%error, %name, "the server's weather preset is not here")
            }
        }
    }
    // A message describes the weather as the server had it when it sent it, so it is one trip
    // out of date by the time it lands. Walking the state on by that much is what keeps the
    // client level with the server rather than a sixth of a second behind it for the whole of
    // a transition. Half the round trip is the estimate the session already keeps for the
    // clock; nothing better is available without a timestamp on every message, and the error
    // in it is smaller than the gap between one message and the next.
    let latency = session
        .session
        .transport()
        .stats(PeerId::SERVER)
        .map_or(0.0, |stats| stats.rtt.as_secs_f32() / 2.0);
    let Some(weather) = world.resource_mut::<Weather>() else {
        return;
    };
    weather.apply_state(&state);
    weather.fast_forward(latency);
    session.stats.weather_messages += 1;
    // The storms are the server's: a client joining mid-storm is under it at once. They are
    // walked on by the trip as the weather was, so a storm is where the server has it now
    // rather than where it was when the message left.
    let Some(mut map) = world.remove_resource::<crate::weather_map::WeatherMap>() else {
        return;
    };
    map.set_storms(state.storms);
    map.humidity = state.humidity;
    // The same forecast, from the client's own file, stood where the server's stands.
    if let (Some(forecast), Some(progress)) = (map.forecast.as_mut(), state.forecast) {
        forecast.set_progress(progress);
    }
    if let Some(weather) = world.resource::<Weather>() {
        if latency > 0.0 {
            map.drift_storms(weather, latency);
        }
        if let Some(forecast) = map.forecast.as_mut()
            && weather.advance_time
            && weather.day_length > 0.0
        {
            forecast.hours += 24.0 * f64::from(latency) / f64::from(weather.day_length);
        }
    }
    world.insert_resource(map);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::WeatherField;

    fn sample() -> WeatherState {
        let mut weather = Weather::default();
        weather.set_target(WeatherField::CloudCover, 0.9, 40.0);
        weather.set_target(WeatherField::WindSpeed, 14.0, 90.0);
        weather.set_target(WeatherField::LightningRate, 30.0, 0.0);
        weather.advance(1.0 / 60.0, 7, Vec3::ZERO);
        let mut state = weather.state();
        state.preset = Some("storm".to_owned());
        state.strikes = vec![
            LightningStrike {
                tick: 5,
                position: Vec3::new(120.5, 0.0, -80.25),
                seed: 0xdead_beef_0bad_f00d,
            },
            LightningStrike {
                tick: 7,
                position: Vec3::new(-3.0, 1.0, 2.0),
                seed: u64::MAX,
            },
        ];
        state
    }

    #[test]
    fn the_state_round_trips() {
        let state = sample();
        let bytes = encode(&state);
        assert!(
            wire::acceptable_from_server(&bytes),
            "{} bytes",
            bytes.len()
        );
        assert_eq!(decode(&bytes).unwrap().unwrap(), state);
        // Every prefix is either another kind of message or a decode error, never a state.
        for cut in 1..bytes.len() {
            assert!(
                !matches!(decode(&bytes[..cut]), Some(Ok(_))),
                "cut at {cut}"
            );
        }
        assert!(decode(&[wire::ACK]).is_none());
    }

    #[test]
    fn a_state_that_arrives_is_the_state_that_is_applied() {
        let state = sample();
        let mut weather = Weather::default();
        weather.set_authority(false);
        weather.apply_state(&decode(&encode(&state)).unwrap().unwrap());
        assert_eq!(weather.state().fields, state.fields);
        assert_eq!(weather.preset_name(), Some("storm"));
        assert_eq!(weather.changes(), state.changes);
        assert_eq!(weather.pending_strikes().len(), 2);
        // Applying the same message twice does not strike twice.
        weather.apply_state(&state);
        assert_eq!(weather.pending_strikes().len(), 2);
        // The next tick fires both, however late they are, and draws none of its own.
        weather.advance(1.0 / 60.0, 99, Vec3::ZERO);
        assert_eq!(weather.strikes.len(), 2);
        assert_eq!(weather.strikes[0].tick, 5, "the server's tick, not ours");
        weather.advance(1.0 / 60.0, 100, Vec3::ZERO);
        assert!(
            weather.strikes.is_empty(),
            "a client draws no bolts of its own"
        );
    }

    #[test]
    fn numbers_that_are_not_numbers_do_not_get_in() {
        let mut state = sample();
        state.time_of_day = f32::NAN;
        assert!(matches!(decode(&encode(&state)), Some(Err(_))));
        let mut state = sample();
        state.strikes[0].position = Vec3::new(f32::INFINITY, 0.0, 0.0);
        assert!(matches!(decode(&encode(&state)), Some(Err(_))));
        // A transition whose numbers are not a walk settles rather than throwing the message
        // away: the rest of it is still the best answer anyone has about the weather.
        assert!(!Transition::restore(0.5, f32::NAN, 1.0, 1.0, 10.0).moving());
        assert_eq!(
            Transition::restore(0.5, 0.0, 1.0, 20.0, 10.0).current(),
            0.5
        );
    }
}
