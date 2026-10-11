//! The numbers: what the player, the weapons and the machines can do.

pub const WALK_SPEED: f32 = 5.5;
pub const SPRINT_SPEED: f32 = 8.5;
pub const JUMP_SPEED: f32 = 5.6;
pub const GRAVITY: f32 = 15.0;
pub const EYE_HEIGHT: f32 = 0.7;
/// Radians of turn per mouse count at sensitivity 1.
pub const LOOK_RADIANS: f32 = 0.0022;
/// Radians per second the arrow keys turn the view by.
pub const KEY_LOOK_SPEED: f32 = 2.2;
pub const PITCH_LIMIT: f32 = 1.48;

pub const MAX_HEALTH: f32 = 100.0;
pub const MAX_SHIELD: f32 = 50.0;
/// Seconds without being hit before the shield starts to come back, and how fast it does.
pub const SHIELD_DELAY: f32 = 4.0;
pub const SHIELD_RATE: f32 = 14.0;
/// What a medkit gives back: `effects/medkit.effect.ron` adds it (Phase 54b), and the pickup's
/// message says it.
pub const HEALTH_PICKUP: f32 = 35.0;

/// The gameplay effects (Phase 54b) a hit and a medkit are: a hit takes the player's
/// `incoming_shield` off the shield and `incoming_health` off the health, a medkit adds
/// [`HEALTH_PICKUP`] health.
pub const HIT_EFFECT: &str = "effects/hit.effect.ron";
pub const MEDKIT_EFFECT: &str = "effects/medkit.effect.ron";

pub const SPREAD_RECOVERY: f32 = 9.0;
pub const KICK_RECOVERY: f32 = 10.0;
pub const SWITCH_TIME: f32 = 0.35;

/// How close to a door's console the player has to be to use it.
pub const INTERACT_RANGE: f32 = 3.4;
pub const PICKUP_RANGE: f32 = 1.4;
pub const DOOR_SECONDS: f32 = 1.1;

pub struct Weapon {
    pub name: &'static str,
    pub damage: f32,
    pub pellets: u32,
    /// Seconds between shots.
    pub interval: f32,
    pub automatic: bool,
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
}

pub const WEAPONS: [Weapon; 3] = [
    Weapon {
        name: "PULSE CARBINE",
        damage: 14.0,
        pellets: 1,
        interval: 0.1,
        automatic: true,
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
    },
    Weapon {
        name: "SCATTERGUN",
        damage: 9.0,
        pellets: 9,
        interval: 0.8,
        automatic: false,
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
    },
    Weapon {
        name: "RAIL LANCE",
        damage: 130.0,
        pellets: 1,
        interval: 1.25,
        automatic: false,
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
    },
];

pub const SCOUT: usize = 0;
pub const TURRET: usize = 1;
pub const CRAWLER: usize = 2;
pub const BULWARK: usize = 3;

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

pub const MACHINES: [Machine; 4] = [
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
];

pub const CRAWLER_TRIGGER: f32 = 2.3;
pub const CRAWLER_FUSE: f32 = 0.65;
pub const CRAWLER_BLAST: f32 = 3.8;
pub const BARREL_BLAST: f32 = 4.8;
pub const BARREL_DAMAGE: f32 = 95.0;

pub const WARDEN_HEALTH: f32 = 1100.0;
pub const NODE_HEALTH: f32 = 140.0;
pub const WARDEN_SCORE: u32 = 5000;
/// Seconds the core stays open once its nodes are gone, before it grows them back.
pub const WARDEN_EXPOSED: f32 = 11.0;
pub const NODE_ORBIT: f32 = 4.6;

/// What each difficulty multiplies the machines' damage by.
pub const DIFFICULTY_DAMAGE: [f32; 3] = [0.55, 1.0, 1.6];
pub const DIFFICULTY_NAMES: [&str; 3] = ["Recruit", "Regular", "Veteran"];
