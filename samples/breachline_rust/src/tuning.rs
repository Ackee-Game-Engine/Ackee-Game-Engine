//! The numbers: what the player, the weapons and the machines can do.
//!
//! What a level is - where its rooms are, what it asks of the player, what it fields - is in
//! `layout.rs`, which is generated. These are the numbers every level shares.

use crate::layout::KINDS;

/// What a save says it is, and what a save has to say to be loaded. It goes up whenever the
/// scenes change enough that a save written before would bring back a world that is not there:
/// 2 is the campaign, and a save without the number is from before it.
pub const SAVE_FORMAT: f64 = 2.0;

pub const WALK_SPEED: f32 = 5.5;
pub const SPRINT_SPEED: f32 = 8.5;
pub const JUMP_SPEED: f32 = 5.6;
pub const EYE_HEIGHT: f32 = 0.7;
/// Radians of turn per mouse count at sensitivity 1.
pub const LOOK_RADIANS: f32 = 0.0022;
/// Radians per second the arrow keys turn the view by.
pub const KEY_LOOK_SPEED: f32 = 2.2;
pub const PITCH_LIMIT: f32 = 1.48;
/// Seconds after walking off an edge that a jump still counts, and seconds before landing that
/// a press of the jump key is remembered for.
pub const COYOTE_TIME: f32 = 0.12;
pub const JUMP_BUFFER: f32 = 0.12;

/// A dash: a burst along the deck the way the player is moving, then a wait before the next.
pub const DASH_SPEED: f32 = 21.0;
pub const DASH_SECONDS: f32 = 0.17;
pub const DASH_COOLDOWN: f32 = 1.6;

/// Falling free of the ship: thrust along the view, a top speed the thrust cannot pass, and a
/// share of the speed shed every second, so that a player drifts but can also stop. The dash
/// is a shove rather than a burst: there is nothing to brace against out here.
pub const THRUST: f32 = 14.0;
pub const DRIFT_SPEED: f32 = 9.0;
pub const DRIFT_DRAG: f32 = 0.6;
pub const DRIFT_DASH: f32 = 10.0;
/// Seconds between the thruster being heard while it is being used.
pub const THRUSTER_INTERVAL: f32 = 0.35;
/// Ice: how fast the walk reaches the speed it is asking for, and how fast it sheds what it
/// has when nothing is asked for. Both far below a deck's, which is why it slides.
pub const ICE_GRIP: f32 = 7.0;
pub const ICE_SLIDE: f32 = 2.5;

/// Aiming down the sights: how fast the gun comes up, what walking costs, and how much of the
/// spread is left.
pub const AIM_RATE: f32 = 9.0;
pub const AIM_WALK: f32 = 0.6;
pub const AIM_SPREAD: f32 = 0.35;
/// Degrees the view widens by at a sprint and in a dash.
pub const SPRINT_FOV: f32 = 4.0;
pub const DASH_FOV: f32 = 9.0;
pub const DEFAULT_FOV: f32 = 78.0;

/// A strike with the gun's stock: always there, whatever the magazines say.
pub const MELEE_DAMAGE: f32 = 55.0;
pub const MELEE_RANGE: f32 = 2.6;
pub const MELEE_SECONDS: f32 = 0.5;
/// How far off the view's centre a machine can be and still be struck, as a cosine.
pub const MELEE_CONE: f32 = 0.72;

pub const MAX_HEALTH: f32 = 100.0;
pub const MAX_SHIELD: f32 = 50.0;
/// Seconds without being hit before the shield starts to come back, and how fast it does.
pub const SHIELD_DELAY: f32 = 4.0;
pub const SHIELD_RATE: f32 = 14.0;
pub const HEALTH_PICKUP: f32 = 35.0;

pub const SPREAD_RECOVERY: f32 = 9.0;
pub const KICK_RECOVERY: f32 = 10.0;
pub const SWITCH_TIME: f32 = 0.35;

/// How close to a door's console the player has to be to use it.
pub const INTERACT_RANGE: f32 = 3.4;
pub const PICKUP_RANGE: f32 = 1.4;
pub const DOOR_SECONDS: f32 = 1.1;
/// How near a thing to carry off the player has to come, and how near a console to work it.
pub const ITEM_RANGE: f32 = 1.6;
pub const CONSOLE_RANGE: f32 = 2.2;
/// Seconds between the ticks of a console being worked.
pub const CONSOLE_TICK: f32 = 0.3;
/// A jump pad throws whoever stands this near it, and will not throw them again at once.
pub const PAD_RADIUS: f32 = 1.2;
pub const PAD_HEIGHT: f32 = 0.6;
pub const PAD_GUARD: f32 = 0.5;
/// Seconds between a hazard being heard while it is being stood in.
pub const BURN_INTERVAL: f32 = 0.5;
/// Seconds of holding a sector that call up another wave.
pub const HOLD_WAVE_SECONDS: f32 = 20.0;
/// What destroying one of a level's targets is worth.
pub const TARGET_SCORE: u32 = 300;

pub struct Weapon {
    pub name: &'static str,
    pub damage: f32,
    pub pellets: u32,
    /// Seconds between shots. A held trigger fires every one of them as fast as this allows.
    pub interval: f32,
    pub magazine: i32,
    /// Rounds in reserve when the weapon is picked up, and the most it can carry.
    pub reserve: i32,
    pub reserve_max: i32,
    pub reload: f32,
    /// Degrees, at rest and at worst; each shot adds `bloom`.
    pub spread_rest: f32,
    pub spread_max: f32,
    pub bloom: f32,
    /// Degrees the view kicks up by.
    pub kick: f32,
    /// How many machines one shot can pass through.
    pub pierce: u32,
    pub sound: &'static str,
    pub tracer: f32,
    /// What an ammunition pickup adds to the reserve.
    pub pickup: i32,
    /// What aiming multiplies the field of view by: the lance has a scope on it.
    pub zoom: f32,
}

pub const WEAPONS: [Weapon; 3] = [
    Weapon {
        name: "PULSE CARBINE",
        damage: 14.0,
        pellets: 1,
        interval: 0.1,
        magazine: 32,
        reserve: 128,
        reserve_max: 256,
        reload: 1.4,
        spread_rest: 0.4,
        spread_max: 3.6,
        bloom: 0.45,
        kick: 0.55,
        pierce: 0,
        sound: "carbine",
        tracer: 0.05,
        pickup: 48,
        zoom: 0.78,
    },
    Weapon {
        name: "SCATTERGUN",
        damage: 9.0,
        pellets: 9,
        interval: 0.8,
        magazine: 6,
        reserve: 18,
        reserve_max: 48,
        reload: 2.0,
        spread_rest: 4.5,
        spread_max: 6.0,
        bloom: 1.5,
        kick: 3.6,
        pierce: 0,
        sound: "scatter",
        tracer: 0.05,
        pickup: 8,
        zoom: 0.86,
    },
    Weapon {
        name: "RAIL LANCE",
        damage: 130.0,
        pellets: 1,
        interval: 1.25,
        magazine: 4,
        reserve: 8,
        reserve_max: 20,
        reload: 2.4,
        spread_rest: 0.05,
        spread_max: 1.5,
        bloom: 1.5,
        kick: 5.0,
        pierce: 3,
        sound: "lance",
        tracer: 0.3,
        pickup: 3,
        zoom: 0.38,
    },
];

pub const SCOUT: usize = 0;
pub const TURRET: usize = 1;
pub const CRAWLER: usize = 2;
pub const BULWARK: usize = 3;
// The kinds the later levels bring. Their stats are below, their models are in the scenes, and
// the fight each of them puts up is `machines.rs`.
pub const MITE: usize = 4;
pub const LANCER: usize = 5;
pub const BOMBARD: usize = 6;
pub const STALKER: usize = 7;
pub const AEGIS: usize = 8;

pub struct Machine {
    pub health: f32,
    pub speed: f32,
    /// Height of the body's centre above the deck.
    pub height: f32,
    /// Seconds between attacks, the damage of one bolt, and how fast it flies.
    pub interval: f32,
    pub damage: f32,
    pub bolt_speed: f32,
    pub score: u32,
}

pub const MACHINES: [Machine; KINDS] = [
    Machine {
        health: 40.0,
        speed: 3.6,
        height: 1.9,
        interval: 1.7,
        damage: 8.0,
        bolt_speed: 17.0,
        score: 100,
    },
    Machine {
        health: 90.0,
        speed: 0.0,
        height: 1.0,
        interval: 2.6,
        damage: 7.0,
        bolt_speed: 24.0,
        score: 150,
    },
    Machine {
        health: 45.0,
        speed: 5.2,
        height: 0.45,
        interval: 0.0,
        damage: 34.0,
        bolt_speed: 0.0,
        score: 125,
    },
    Machine {
        health: 320.0,
        speed: 1.7,
        height: 1.4,
        interval: 2.4,
        damage: 10.0,
        bolt_speed: 15.0,
        score: 400,
    },
    // A mite: quick, tiny and worth little, and never alone.
    Machine {
        health: 18.0,
        speed: 6.5,
        height: 1.5,
        interval: 1.2,
        damage: 5.0,
        bolt_speed: 16.0,
        score: 50,
    },
    // A lancer: rooted, and its one shot is worth being behind something for.
    Machine {
        health: 70.0,
        speed: 0.0,
        height: 1.1,
        interval: 4.0,
        damage: 40.0,
        bolt_speed: 60.0,
        score: 200,
    },
    // A bombard: a mortar on legs, which will lob its shells over cover once it has any.
    Machine {
        health: 160.0,
        speed: 1.2,
        height: 0.9,
        interval: 5.0,
        damage: 30.0,
        bolt_speed: 0.0,
        score: 250,
    },
    // A stalker: fast and silent, and meant to be dealt with before it arrives.
    Machine {
        health: 85.0,
        speed: 6.0,
        height: 0.8,
        interval: 1.1,
        damage: 22.0,
        bolt_speed: 0.0,
        score: 225,
    },
    // An aegis: a wall that walks, and shelters whatever is behind it.
    Machine {
        health: 220.0,
        speed: 2.0,
        height: 1.3,
        interval: 2.2,
        damage: 9.0,
        bolt_speed: 16.0,
        score: 300,
    },
];

/// What a shot to a machine's eye is multiplied by, and how near the eye it has to land.
pub const CRIT_DAMAGE: f32 = 2.0;
pub const CRIT_RADIUS: [f32; KINDS] = [0.27, 0.3, 0.36, 0.4, 0.2, 0.3, 0.35, 0.3, 0.32];
/// Seconds a machine's eye swells for before it fires: the warning.
pub const WINDUP: f32 = 0.4;
/// Damage worth this much of a machine's health, taken all at once or near enough, staggers
/// it: its next shot is put off. Pellets add up, which is what the scattergun is for. What it
/// has taken drains away at `STAGGER_DRAIN` of its health a second, and once staggered it
/// cannot be again for `STAGGER_REST` seconds, so nothing can be held helpless.
pub const STAGGER_SHARE: f32 = 0.22;
pub const STAGGER_SECONDS: f32 = 0.45;
pub const STAGGER_DRAIN: f32 = 0.5;
pub const STAGGER_REST: f32 = 1.5;
/// How close two machines may come before they push apart.
pub const SEPARATION: f32 = 1.7;

/// Kills in quick succession are a chain: each one is worth more, up to a limit.
pub const CHAIN_SECONDS: f32 = 4.5;
pub const CHAIN_STEP: f32 = 0.25;
pub const CHAIN_MAX: u32 = 8;
/// What a kill through the eye adds to its score.
pub const CRIT_BONUS: f32 = 0.5;
/// Points a second under the mission's par is worth when it is finished.
pub const TIME_BONUS: f32 = 8.0;

/// What machines leave behind. The chance rises the shorter the player is of the thing.
pub const DROP_HEALTH: f32 = 12.0;
/// The share of an ammunition pickup a drop is worth, for the gun in hand and for the others.
pub const DROP_AMMO_SHARE: f32 = 0.3;
pub const DROP_AMMO_OTHERS: f32 = 0.12;
pub const DROP_SECONDS: f32 = 25.0;
/// Inside this, a drop flies to the player.
pub const DROP_MAGNET: f32 = 3.6;

pub const CRAWLER_TRIGGER: f32 = 2.3;
pub const CRAWLER_FUSE: f32 = 0.65;
pub const CRAWLER_BLAST: f32 = 3.8;

/// A mite: how near it has to come to bite, how far it backs off before it comes again, how
/// wide and how fast it weaves on the way in, and the least a swarm's bite may be heard apart.
/// Ten of them arriving at once is one sound, not ten.
pub const MITE_BITE: f32 = 1.6;
pub const MITE_BACKOFF: f32 = 3.0;
pub const MITE_WEAVE: f32 = 1.2;
pub const MITE_WEAVE_RATE: f32 = 3.4;
pub const MITE_VOICE: f32 = 0.4;

/// A lancer: how far off it will take a shot, how fast it turns, how long it charges, and how
/// much of that charge follows the player before the aim is locked and moving out of the way
/// starts to work. Its thread of light is the warning, and how wide it is drawn is what makes
/// it readable from the far end of a level.
pub const LANCER_RANGE: f32 = 90.0;
pub const LANCER_TURN: f32 = 1.5;
pub const LANCER_CHARGE: f32 = 1.6;
pub const LANCER_LOCK: f32 = 0.75;
pub const LANCER_SIGHT: f32 = 0.05;
/// Where its barrel ends, in the machine.
pub const LANCER_MUZZLE: [f32; 3] = [0.0, 0.25, -1.95];

/// A bombard: how near it comes before it stops creeping, how far it will drop a shell, how
/// long one is in the air, how high the arc goes when there is room for it, how near landing a
/// shell is heard coming, and the blast at the end of it. No line of sight anywhere in that
/// list: being behind something is no answer to a mortar, which is the whole of its point.
pub const BOMBARD_CLOSE: f32 = 30.0;
pub const BOMBARD_RANGE: f32 = 60.0;
pub const SHELL_FLIGHT: f32 = 2.2;
pub const SHELL_PEAK: f32 = 8.0;
pub const SHELL_WHISTLE: f32 = 0.9;
pub const SHELL_BLAST: f32 = 3.6;
/// Where its tube ends, in the machine.
pub const BOMBARD_MUZZLE: [f32; 3] = [0.0, 1.35, -0.55];

/// A stalker: how near it comes before it drops its cloak, how far off or how long unseen puts
/// it back under one, how near it slashes from, and how long it circles before closing again.
/// What is left of its eye while it is cloaked is the one thing that gives it away.
pub const STALKER_REVEAL: f32 = 9.0;
pub const STALKER_HIDE: f32 = 16.0;
pub const STALKER_PATIENCE: f32 = 3.0;
pub const STALKER_SLASH: f32 = 2.1;
pub const STALKER_CIRCLE: f32 = 1.0;
pub const STALKER_GLINT: f32 = 0.8;

/// An aegis: how far it will fire, how fast it turns - slowly, so that it can be got round,
/// and most of all with a dash - how many bolts a burst is, and how much of the world in front
/// of it its shield covers, as the cosine of the half-angle.
pub const AEGIS_RANGE: f32 = 30.0;
pub const AEGIS_TURN: f32 = 1.2;
pub const AEGIS_BURST: u32 = 3;
pub const AEGIS_ARC: f32 = 0.5;

/// The Overmind's beam: seconds between sweeps, the warning before one, how long the sweep
/// takes, how far round it goes, how far it reaches, how near it the player has to be to be
/// burned, at what height it is drawn and what it costs a second.
pub const BEAM_INTERVAL: f32 = 9.0;
pub const BEAM_CHARGE: f32 = 1.4;
pub const BEAM_SWEEP: f32 = 3.0;
pub const BEAM_ARC: f32 = 200.0;
pub const BEAM_RANGE: f32 = 34.0;
pub const BEAM_HALF_ANGLE: f32 = 4.0;
pub const BEAM_HEIGHT: f32 = 1.15;
/// How far out from the core's axis the beam begins. A core stands in something, and at chest
/// height that something is solid: the beam has to be out of its own housing before it is a
/// beam at all.
pub const BEAM_START: f32 = 3.2;
pub const BEAM_DAMAGE: f32 = 30.0;
/// How many of the tracer pool a sweep takes for itself, off the end of it.
pub const BEAM_TRACERS: usize = 2;
/// What is left of the Overmind when it stops holding back.
pub const ENRAGE_SHARE: f32 = 0.35;
pub const BARREL_BLAST: f32 = 4.8;
pub const BARREL_DAMAGE: f32 = 95.0;

pub const NODE_HEALTH: f32 = 140.0;
pub const WARDEN_SCORE: u32 = 5000;
/// Seconds the core stays open once its nodes are gone, before it grows them back.
pub const WARDEN_EXPOSED: f32 = 11.0;
pub const NODE_ORBIT: f32 = 4.6;

// ----- The weather, ABI 1.15 ---------------------------------------------------------------

/// The two missions the weather happens on. Everywhere else is a deck under a roof or the
/// vacuum, and their scenes have no `weather` section at all.
pub const CINDER: usize = 2;
pub const FROST: usize = 6;

/// The presets the two planet missions ship, inside their own assets. A name with a `/` in it
/// is a path relative to the asset directory, taken literally; a bare one would be looked for
/// in a `content/weather` beside the assets and in each directory above, which is the engine's
/// six and not these.
pub const CINDER_CLEAR: &str = "content/weather/cinder_clear.weather.ron";
pub const CINDER_STORM: &str = "content/weather/cinder_storm.weather.ron";
pub const FROST_SNOW: &str = "content/weather/frost_snow.weather.ron";
pub const FROST_BLIZZARD: &str = "content/weather/frost_blizzard.weather.ron";

/// One step of a mission's weather.
pub struct WeatherStep {
    /// The preset to apply, or empty to change the fields below on the weather in force. A
    /// step with no preset leans on whatever the last one asked for: the wind gets up and the
    /// air thickens, and everything else goes on being what it was.
    pub preset: &'static str,
    /// Seconds the change takes.
    pub seconds: f32,
    /// Metres a second of wind to ask for; zero asks for whatever the preset says.
    pub wind: f32,
    /// Added to the fog density the weather has; zero leaves it.
    pub fog: f32,
    /// Strikes a minute to hold the storm to once its change has arrived; negative leaves the
    /// preset's own rate alone.
    pub rate: f32,
    /// Said once, when the step is reached.
    pub toast: &'static str,
}

/// Seconds a pinned field takes to arrive once the preset it was waiting for has. Not zero:
/// the wind jumping four metres a second between one frame and the next is heard in the bed
/// under it as a click.
pub const PIN_SECONDS: f32 = 6.0;

/// The dust storm on Cinder Plain, a step for every relay dish that comes down. Clear while
/// the plain is talking to the fleet, and on you by the time it has stopped.
///
/// The bolts belong to the last dish. `cinder_storm` asks for four strikes a minute of its
/// own, and a rate is a field like any other, so it walks up over the transition with the
/// cloud and the wind - which is a bolt or two announcing the storm - and is then held at zero
/// until the plain is quiet. The rate cannot be held down *during* the transition: setting one
/// field sets them all, and a storm stopped half way is not a storm.
pub const CINDER_STEPS: [WeatherStep; 4] = [
    WeatherStep {
        preset: CINDER_CLEAR,
        seconds: 8.0,
        wind: 0.0,
        fog: 0.0,
        rate: -1.0,
        toast: "",
    },
    WeatherStep {
        preset: "",
        seconds: 40.0,
        wind: 12.0,
        fog: 0.004,
        rate: -1.0,
        toast: "",
    },
    WeatherStep {
        preset: CINDER_STORM,
        seconds: 60.0,
        wind: 0.0,
        fog: 0.0,
        rate: 0.0,
        toast: "",
    },
    WeatherStep {
        preset: CINDER_STORM,
        seconds: 20.0,
        wind: 0.0,
        fog: 0.0,
        rate: 4.0,
        toast: "The storm is on you. Get inside.",
    },
];

/// The blizzard on Frost Shelf, a step for every data core carried off. No lightning out here:
/// what the shelf has instead is the wind, and the ice that lets it move you.
pub const FROST_STEPS: [WeatherStep; 4] = [
    WeatherStep {
        preset: FROST_SNOW,
        seconds: 8.0,
        wind: 0.0,
        fog: 0.0,
        rate: -1.0,
        toast: "",
    },
    WeatherStep {
        preset: "",
        seconds: 30.0,
        wind: 16.0,
        fog: 0.0,
        rate: -1.0,
        toast: "",
    },
    WeatherStep {
        preset: FROST_BLIZZARD,
        seconds: 50.0,
        wind: 0.0,
        fog: 0.0,
        rate: -1.0,
        toast: "",
    },
    WeatherStep {
        preset: FROST_BLIZZARD,
        seconds: 25.0,
        wind: 28.0,
        fog: 0.01,
        rate: -1.0,
        toast: "Whiteout. Get to the hut.",
    },
];

/// A bolt: how near it has to land to be worth 30 health, how near a machine has to be for it
/// to take one, how far off one is still felt as a shake, and how long the white of a near one
/// takes to leave the screen.
pub const BOLT_NEAR: f32 = 8.0;
pub const BOLT_DAMAGE: f32 = 30.0;
pub const BOLT_KILL: f32 = 6.0;
pub const BOLT_FELT: f32 = 200.0;
pub const BOLT_FLASH: f32 = 0.35;

/// What the wind carries a body at along the ground: metres a second for every metre a second
/// of wind, squared. Drag goes with the square of the speed, so the blizzard's twenty-eight
/// leans five times as hard as the twelve the shelf opens in - a couple of metres a second of
/// drift against half of one.
pub const WIND_CARRY: f32 = 0.0028;
/// The share of it a boot with grip feels. Ice keeps the lot, which is the whole difference
/// between a nuisance and a mission that has to be leaned into.
pub const WIND_GRIP: f32 = 0.25;

/// What a bed's level follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follows {
    /// Nothing: a room sounds the same all mission.
    Steady,
    /// The weather's wind, full at [`BED_FULL_WIND`].
    Wind,
    /// What is falling, when what is falling is snow.
    Snow,
}

/// A looping bed under a mission.
pub struct Bed {
    /// The file, under `sounds/`, without its extension.
    pub file: &'static str,
    /// What it plays at with its level full, before the player's own volume.
    pub volume: f32,
    pub follows: Follows,
}

/// Metres a second of wind that counts as a bed at full voice.
pub const BED_FULL_WIND: f32 = 24.0;
/// Seconds a bed takes to fade out when the game leaves the scene it belongs to.
pub const BED_FADE: f32 = 0.4;
/// The most beds one mission has: Frost Shelf's wind and the hiss of the snow in it.
pub const BEDS_MAX: usize = 2;

/// What plays under each mission. A freighter and a spire hum, the vacuum has the suit in it,
/// the plain has its dust and the shelf has the wind and the snow, and the two of those are the
/// only ones that follow anything: everywhere else the weather is not there to be followed.
pub const BEDS: [&[Bed]; 10] = [
    &[Bed {
        file: "hum_bed",
        volume: 0.35,
        follows: Follows::Steady,
    }],
    &[Bed {
        file: "space_bed",
        volume: 0.4,
        follows: Follows::Steady,
    }],
    &[Bed {
        file: "dust_bed",
        volume: 0.55,
        follows: Follows::Wind,
    }],
    // Deepcore is a mine, and a mine is quiet: the hum is there to be noticed when it stops.
    &[Bed {
        file: "hum_bed",
        volume: 0.18,
        follows: Follows::Steady,
    }],
    &[Bed {
        file: "lava_bed",
        volume: 0.5,
        follows: Follows::Steady,
    }],
    &[Bed {
        file: "biodome_bed",
        volume: 0.4,
        follows: Follows::Steady,
    }],
    &[
        Bed {
            file: "wind_bed",
            volume: 0.55,
            follows: Follows::Wind,
        },
        Bed {
            file: "snow_bed",
            volume: 0.4,
            follows: Follows::Snow,
        },
    ],
    &[Bed {
        file: "hum_bed",
        volume: 0.35,
        follows: Follows::Steady,
    }],
    &[Bed {
        file: "hum_bed",
        volume: 0.35,
        follows: Follows::Steady,
    }],
    &[Bed {
        file: "nexus_bed",
        volume: 0.45,
        follows: Follows::Steady,
    }],
];

/// What each difficulty multiplies the machines' damage by.
pub const DIFFICULTY_DAMAGE: [f32; 3] = [0.55, 1.0, 1.6];
/// And their rate of fire and their bolts' speed by; and how far ahead of a moving player a
/// scout aims, as a share of the full lead.
pub const DIFFICULTY_PACE: [f32; 3] = [0.85, 1.0, 1.2];
pub const DIFFICULTY_LEAD: [f32; 3] = [0.0, 0.35, 0.85];
pub const DIFFICULTY_NAMES: [&str; 3] = ["Recruit", "Regular", "Veteran"];
