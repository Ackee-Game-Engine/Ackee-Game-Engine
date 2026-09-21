//! The five machines the later missions bring, and the beam the Overmind sweeps its floor with.
//!
//! The first four kinds - scout, turret, crawler, bulwark - are one room's worth of fight
//! between them: something that circles, something rooted, something that runs at you and
//! something that walks. These five are the answers to a player who has learned that room.
//!
//! A **mite** is never one mite. It flies at the chest in three dimensions, weaving so that a
//! swarm arrives as a cloud rather than a queue, bites, and backs off; the answer to it is the
//! scattergun, or a doorway.
//!
//! A **lancer** does not move at all. It turns, it charges, and while it charges it draws a
//! thread of light from its muzzle to the thing it means to hit - which for the first part of
//! the charge is wherever the player is, and after that is wherever the player *was*. That is
//! the whole of the fight: the thread says both that a shot is coming and where it is going,
//! and there is time to stop being there.
//!
//! A **bombard** is the answer to cover. It asks for no line of sight; it puts a mark on the
//! ground where its shell will land, and the shell comes over whatever the player is behind.
//! Standing still is what it punishes, and the mark is a fair warning that says so.
//!
//! A **stalker** is barely there. Cloaked, all a player has to find it by is the glint of its
//! eye; it uncloaks when it is close enough to matter or when it is hurt, runs the player down,
//! slashes, and circles off. Its wind-up is short but it is there, and a dash beats it.
//!
//! An **aegis** carries a wall. Anything that comes at its face is turned away - a shot, a
//! swing - and the answers are to get round it, to find the eye behind the slab, or to put a
//! blast under it, which goes round the shield the way a blast goes round everything. It turns
//! slowly on purpose: with the dash, getting behind it is a thing a player can decide to do.
//!
//! Everything in here obeys the same rules the first four do: the difficulty's `pace` and its
//! damage scale, the swelling eye before any attack, stagger and flinch, the walls and the
//! bounds of the sector, `ctx.random*` and nothing else for randomness, and the ground asked of
//! the terrain where the sector is out of doors.

use ackee::prelude::*;

use crate::combat::{Machine, Sense, facing, horizontal};
use crate::layout::*;
use crate::tuning::*;
use crate::{Game, flat, moved, wrap};

/// A bombard's shell, in the air. Eight of them are shared out among every bombard in the
/// level, which is what stops a line of them filling the sky; a bombard with none left to fire
/// simply holds its fire until one lands.
#[derive(Debug, Default, Clone)]
pub(crate) struct Shell {
    pub entity: Entity,
    /// The ring on the ground where it will land, put there the moment it is fired.
    pub mark: Entity,
    pub active: bool,
    pub from: Vec3,
    pub to: Vec3,
    /// How high above the straight line between them the arc goes.
    pub peak: f32,
    pub time: f32,
    pub flight: f32,
    pub damage: f32,
    /// Whether it has been heard coming yet.
    pub whistled: bool,
}

impl Game {
    // ----- The mite ----------------------------------------------------------------------------

    /// A swarm flyer: straight at the chest, weaving, and close enough to bite.
    pub(crate) fn run_mite(
        &mut self,
        ctx: &mut Context<'_>,
        m: &mut Machine,
        at: &mut Vec3,
        sense: &Sense,
    ) -> (Quat, f32) {
        let stats = &MACHINES[MITE];
        m.phase += sense.dt * MITE_WEAVE_RATE;
        m.retreat = (m.retreat - sense.dt).max(0.0);

        // The weave is across the line of flight and a little up and down it, on two beats that
        // do not share a period: ten of them on the same line would be one thick line.
        let straight = sense.to_player.normalize_or_zero();
        let across = straight.cross(Vec3::Y).normalize_or_zero();
        let over = across.cross(straight).normalize_or_zero();
        let weave = across * (m.phase.sin() * MITE_WEAVE)
            + over * ((m.phase * 0.7 + 1.3).sin() * MITE_WEAVE * 0.6);
        // Backing off after a bite is the one time it goes the other way, and it goes straight.
        let wanted = if m.retreat > 0.0 {
            -straight
        } else {
            (straight + weave * 0.35 + sense.apart * 1.5).normalize_or_zero()
        };
        let step = wanted * stats.speed * sense.dt;
        if !self.advance(ctx, at, step, m.sector, 0.4) {
            // A wall in the way: go round it rather than into it, either way for a while.
            let slide =
                (across * m.side + Vec3::Y * 0.3).normalize_or_zero() * stats.speed * sense.dt;
            if !self.advance(ctx, at, slide, m.sector, 0.4) {
                m.side = -m.side;
            }
        }
        // It flies, so what holds it in is the room rather than any deck it stands on. Inside,
        // that is the sector's own floor and ceiling - a mite's `ground` is only the height it
        // was let go at, and holding it to that would leave a swarm hanging over the player's
        // head out of reach of its own teeth. Out of doors the ground is really there, and
        // really moves, so out there it is the terrain under it that it may not go through.
        let bounds = &self.level().sectors[m.sector];
        let floor = if bounds.outdoor {
            m.ground + 0.35
        } else {
            bounds.lo[1] + 0.5
        };
        at.y = at.y.clamp(floor, bounds.hi[1] - 0.5);
        // Far enough off, it stops backing away and comes again.
        if m.retreat > 0.0 && sense.distance > MITE_BACKOFF {
            m.retreat = 0.0;
        }

        // Even a bite is warned of: the eye swells, and then it lands.
        if m.windup > 0.0 {
            m.windup -= sense.dt;
            if m.windup <= 0.0 {
                m.windup = 0.0;
                m.cooldown = stats.interval / sense.pace;
                m.retreat = 1.0;
                // It may have been shoved off in the meantime, and a bite that lands from
                // three metres away is not a bite.
                if sense.distance < MITE_BITE * 1.4 {
                    self.hurt_player(ctx, stats.damage, *at);
                    self.mite_bite(ctx, *at);
                }
            }
        } else if m.retreat <= 0.0 && m.cooldown <= 0.0 && sense.distance < MITE_BITE {
            m.windup = WINDUP * 0.5;
        }
        let swell = if m.windup > 0.0 {
            1.0 - m.windup / (WINDUP * 0.5)
        } else {
            0.0
        };
        (facing(sense.to_player), swell)
    }

    /// A swarm biting is one sound however many of them are biting: ten mites reaching the
    /// player in the same frame is common, and ten of anything at once is noise.
    fn mite_bite(&mut self, ctx: &mut Context<'_>, at: Vec3) {
        if self.mite_voice > 0.0 {
            return;
        }
        self.mite_voice = MITE_VOICE;
        self.sound_at(ctx, "mite", 0.6, at);
    }

    // ----- The lancer --------------------------------------------------------------------------

    /// The long shot. It turns to face, charges with its sight drawn out along the line it
    /// means to fire down, locks that line before the end of the charge, and fires.
    pub(crate) fn run_lancer(
        &mut self,
        ctx: &mut Context<'_>,
        m: &mut Machine,
        at: &mut Vec3,
        sense: &Sense,
    ) -> (Quat, f32) {
        let stats = &MACHINES[LANCER];
        let chest = *at + sense.to_player;
        at.y = m.ground + stats.height;
        let charge = LANCER_CHARGE / sense.pace;

        // Rooted, so what it does is turn: fast enough to be a threat at a distance, slow
        // enough that stepping round a corner and back out again costs it the shot.
        let wanted = if m.windup > 0.0 {
            m.aim - *at
        } else {
            sense.to_player
        };
        let flat_wanted = horizontal(wanted).normalize_or_zero();
        let error = wrap((-flat_wanted.x).atan2(-flat_wanted.z) - m.yaw);
        let turn = LANCER_TURN * sense.pace * sense.dt;
        m.yaw = wrap(m.yaw + error.clamp(-turn, turn));
        m.pitch = (wanted.y / wanted.length().max(0.1))
            .clamp(-0.8, 0.8)
            .asin();
        let rotation = Quat::from_rotation_y(m.yaw) * Quat::from_rotation_x(m.pitch);
        let muzzle = *at + rotation * Vec3::from(LANCER_MUZZLE);

        if m.windup > 0.0 {
            m.windup -= sense.dt;
            let gone = 1.0 - (m.windup / charge).clamp(0.0, 1.0);
            if gone < LANCER_LOCK {
                // Still following: losing sight of the player now calls the whole thing off,
                // which is what makes breaking the line of sight the answer to a lancer.
                if !sense.sight {
                    m.windup = 0.0;
                    m.cooldown = m.cooldown.max(1.0);
                    self.park_sight(ctx, m);
                    return (rotation, 0.0);
                }
                m.aim = chest;
            }
            if m.windup <= 0.0 {
                m.windup = 0.0;
                m.cooldown = stats.interval / sense.pace;
                let direction = (m.aim - muzzle).normalize_or_zero();
                self.launch(
                    ctx,
                    muzzle + direction * 0.6,
                    direction,
                    stats.bolt_speed * sense.pace,
                    stats.damage,
                );
                self.sound_at(ctx, "lancer_fire", 0.85, *at);
                self.park_sight(ctx, m);
                return (rotation, 0.0);
            }
            self.draw_sight(ctx, m, muzzle);
            return (rotation, gone);
        }

        // Not charging: the sight is down, and stays down until it has turned far enough on to
        // the player to be worth starting. A stagger lands here too, having zeroed the charge.
        self.park_sight(ctx, m);
        let engaged = sense.sight && sense.distance < LANCER_RANGE && error.abs() < 0.35;
        if engaged && m.cooldown <= 0.0 {
            m.windup = charge;
            m.aim = chest;
            self.sound_at(ctx, "lancer_charge", 0.7, *at);
        }
        (rotation, 0.0)
    }

    /// The thread of light, from the muzzle to whatever the shot is lined up on. The child is a
    /// unit cube and the body is already pointing down the line, so drawing it is a translation
    /// half its length along the machine's own -Z and a scale to its length.
    fn draw_sight(&self, ctx: &mut Context<'_>, m: &Machine, muzzle: Vec3) {
        let length = muzzle.distance(m.aim).max(0.2);
        let local = Vec3::from(LANCER_MUZZLE) - Vec3::new(0.0, 0.0, length * 0.5);
        ctx.set_local_transform_of(
            m.sight,
            &Transform {
                scale: Vec3::new(LANCER_SIGHT, LANCER_SIGHT, length),
                ..flat(local.x, local.y, local.z)
            },
        );
    }

    fn park_sight(&self, ctx: &mut Context<'_>, m: &Machine) {
        ctx.set_local_transform_of(m.sight, &flat(0.0, PARK_Y, 0.0));
    }

    // ----- The bombard -------------------------------------------------------------------------

    /// The mortar. It keeps its distance, and what it does over that distance ignores every
    /// wall between the two of them.
    pub(crate) fn run_bombard(
        &mut self,
        ctx: &mut Context<'_>,
        m: &mut Machine,
        at: &mut Vec3,
        sense: &Sense,
    ) -> (Quat, f32) {
        let stats = &MACHINES[BOMBARD];
        let range = horizontal(sense.to_player).length();
        // It creeps, and only until it is near enough to be in business.
        if range > BOMBARD_CLOSE {
            let step = (sense.flat_to + sense.apart).normalize_or_zero() * stats.speed * sense.dt;
            if !self.advance(ctx, at, step, m.sector, 1.1) {
                let slide = Vec3::new(-sense.flat_to.z, 0.0, sense.flat_to.x)
                    * m.side
                    * stats.speed
                    * sense.dt;
                if !self.advance(ctx, at, slide, m.sector, 1.1) {
                    m.side = -m.side;
                }
            }
            m.phase += sense.dt * 3.0;
        }
        at.y = m.ground + stats.height + m.phase.sin().abs() * 0.04;
        m.yaw = (-sense.flat_to.x).atan2(-sense.flat_to.z);
        let rotation = Quat::from_rotation_y(m.yaw);

        // The eye swells while the tube comes up, and the shell leaves when it has.
        if m.windup > 0.0 {
            m.windup -= sense.dt;
            if m.windup <= 0.0 {
                m.windup = 0.0;
                let muzzle = *at + rotation * Vec3::from(BOMBARD_MUZZLE);
                if self.lob_shell(ctx, m.sector, muzzle, stats.damage, sense.lead) {
                    m.cooldown = stats.interval / sense.pace;
                    self.sound_at(ctx, "mortar_launch", 0.8, *at);
                } else {
                    // Every shell in the level is already in the air: wait for one to land.
                    m.cooldown = 0.6;
                }
            }
        } else if m.cooldown <= 0.0 && range < BOMBARD_RANGE {
            m.windup = WINDUP * 1.5;
        }
        let swell = if m.windup > 0.0 {
            1.0 - m.windup / (WINDUP * 1.5)
        } else {
            0.0
        };
        (rotation, swell)
    }

    /// Fires one shell at where the player is going to be, and lays the mark for it. False if
    /// the pool had none free.
    fn lob_shell(
        &mut self,
        ctx: &mut Context<'_>,
        sector: usize,
        from: Vec3,
        damage: f32,
        lead: f32,
    ) -> bool {
        let Some(index) = self.shells.iter().position(|shell| !shell.active) else {
            return false;
        };
        let player = ctx.transform().translation;
        // Where the player will be in the time the shell is in the air, as far as the
        // difficulty is willing to work it out, and never outside the room.
        let ahead = player + horizontal(self.velocity) * (SHELL_FLIGHT * lead);
        let bounds = &self.level().sectors[sector];
        let to = Vec3::new(
            ahead.x.clamp(bounds.lo[0] + 1.0, bounds.hi[0] - 1.0),
            0.0,
            ahead.z.clamp(bounds.lo[2] + 1.0, bounds.hi[2] - 1.0),
        );
        let ground = self.ground_at(ctx, sector, Vec3::new(to.x, player.y - 0.95, to.z));
        let to = Vec3::new(to.x, ground, to.z);
        // Eight metres of arc, or whatever the ceiling leaves: a shell that goes through the
        // deck above is a shell that never arrives.
        let ceiling = bounds.hi[1] - 0.5;
        let peak = SHELL_PEAK.min(ceiling - from.y.max(to.y)).max(1.2);

        let shell = &mut self.shells[index];
        shell.active = true;
        shell.from = from;
        shell.to = to;
        shell.peak = peak;
        shell.time = 0.0;
        shell.flight = SHELL_FLIGHT;
        shell.damage = damage;
        shell.whistled = false;
        let (entity, mark) = (shell.entity, shell.mark);
        ctx.set_transform_of(entity, &moved(ctx, entity, from));
        // The mark is the warning, and it is there from the moment the shell is: a ring on the
        // deck the size of what is coming.
        ctx.set_transform_of(
            mark,
            &Transform {
                scale: Vec3::new(SHELL_BLAST * 1.5, 0.05, SHELL_BLAST * 1.5),
                ..flat(to.x, to.y + 0.06, to.z)
            },
        );
        true
    }

    /// Shells in the air: along their arc, heard coming, and then a blast where the mark is.
    /// They belong to nobody, so a bombard that dies while one is up still lands it.
    pub(crate) fn run_shells(&mut self, ctx: &mut Context<'_>, dt: f32) {
        for index in 0..self.shells.len() {
            if !self.shells[index].active {
                continue;
            }
            let mut shell = self.shells[index].clone();
            shell.time += dt;
            let left = shell.flight - shell.time;
            if left <= SHELL_WHISTLE && !shell.whistled {
                shell.whistled = true;
                self.sound_at(ctx, "mortar_whistle", 0.65, shell.to);
            }
            if left <= 0.0 {
                shell.active = false;
                self.shells[index] = shell.clone();
                self.park_shell(ctx, index);
                self.explode(ctx, shell.to, SHELL_BLAST, shell.damage);
                continue;
            }
            // A parabola between the two points: `4 * peak * u * (1 - u)` is zero at either end
            // and `peak` in the middle, whatever the two ends are.
            let along = (shell.time / shell.flight).clamp(0.0, 1.0);
            let arc = 4.0 * shell.peak * along * (1.0 - along);
            let now = shell.from.lerp(shell.to, along) + Vec3::Y * arc;
            let entity = shell.entity;
            ctx.set_transform_of(entity, &moved(ctx, entity, now));
            self.shells[index] = shell;
        }
    }

    pub(crate) fn park_shell(&self, ctx: &mut Context<'_>, index: usize) {
        let (entity, mark) = (self.shells[index].entity, self.shells[index].mark);
        let slot = index as f32 * 1.2;
        ctx.set_transform_of(entity, &moved(ctx, entity, Vec3::new(slot, PARK_Y, 12.0)));
        ctx.set_transform_of(mark, &moved(ctx, mark, Vec3::new(slot, PARK_Y, 14.0)));
    }

    // ----- The stalker -------------------------------------------------------------------------

    /// The hunter. Hidden until it is close, and then a knife.
    pub(crate) fn run_stalker(
        &mut self,
        ctx: &mut Context<'_>,
        m: &mut Machine,
        at: &mut Vec3,
        sense: &Sense,
    ) -> (Quat, f32) {
        let stats = &MACHINES[STALKER];
        m.retreat = (m.retreat - sense.dt).max(0.0);
        m.unseen = if sense.sight {
            0.0
        } else {
            m.unseen + sense.dt
        };
        // A hit gives it away whatever it was doing, and so does coming close enough to be
        // heard; going back under the cloak takes losing the player, or getting away.
        let hurt = m.flinch > 0.0;
        if m.cloaked && (sense.distance < STALKER_REVEAL || hurt) {
            m.cloaked = false;
            self.sound_at(ctx, "stalker_decloak", 0.75, *at);
        } else if !m.cloaked
            && !hurt
            && (sense.distance > STALKER_HIDE || m.unseen > STALKER_PATIENCE)
        {
            m.cloaked = true;
        }
        // Cloaked, there is nothing of it there to see but the eye, which is left as a glint:
        // a player who is looking for it can still find it, and shoot it.
        let body = if m.cloaked {
            Transform {
                translation: Vec3::new(0.0, PARK_Y, 0.0),
                ..m.body_rest
            }
        } else {
            m.body_rest
        };
        ctx.set_local_transform_of(m.body, &body);

        // It runs the player down the way a crawler does: into whatever is in the way, and
        // then along it. Having slashed, it circles rather than standing in reach.
        let going = if m.retreat > 0.0 {
            let tangent = Vec3::new(-sense.flat_to.z, 0.0, sense.flat_to.x) * m.side;
            (tangent - sense.flat_to * 0.35).normalize_or_zero()
        } else {
            (sense.flat_to + sense.apart).normalize_or_zero()
        };
        let step = going * stats.speed * sense.dt;
        if !self.advance(ctx, at, step, m.sector, 0.55) {
            let slide = Vec3::new(-going.z, 0.0, going.x) * m.side * stats.speed * sense.dt;
            if !self.advance(ctx, at, slide, m.sector, 0.55) {
                m.side = -m.side;
            }
        }
        m.phase += sense.dt * 11.0;
        at.y = m.ground + stats.height + m.phase.sin().abs() * 0.07;
        m.yaw = (-sense.flat_to.x).atan2(-sense.flat_to.z);
        let rotation = Quat::from_rotation_y(m.yaw);

        // The wind-up is short - it is a blade, not a gun - but it is there, and a dash out of
        // reach inside it is the answer.
        if m.windup > 0.0 {
            m.windup -= sense.dt;
            if m.windup <= 0.0 {
                m.windup = 0.0;
                m.cooldown = stats.interval / sense.pace;
                m.retreat = STALKER_CIRCLE;
                if sense.distance < STALKER_SLASH * 1.3 {
                    self.hurt_player(ctx, stats.damage, *at);
                    self.sound_at(ctx, "stalker_slash", 0.8, *at);
                }
            }
        } else if !m.cloaked
            && m.retreat <= 0.0
            && m.cooldown <= 0.0
            && sense.distance < STALKER_SLASH
        {
            m.windup = WINDUP * 0.75;
        }
        let swell = if m.cloaked {
            -STALKER_GLINT
        } else if m.windup > 0.0 {
            1.0 - m.windup / (WINDUP * 0.75)
        } else {
            0.0
        };
        (rotation, swell)
    }

    // ----- The aegis ---------------------------------------------------------------------------

    /// The walking wall. Slow to walk, slower to turn, and everything in front of it is wasted.
    pub(crate) fn run_aegis(
        &mut self,
        ctx: &mut Context<'_>,
        m: &mut Machine,
        at: &mut Vec3,
        sense: &Sense,
    ) -> (Quat, f32) {
        let stats = &MACHINES[AEGIS];
        let chest = *at + sense.to_player;
        if horizontal(sense.to_player).length() > 7.0 {
            let step = (sense.flat_to + sense.apart).normalize_or_zero() * stats.speed * sense.dt;
            if !self.advance(ctx, at, step, m.sector, 0.8) {
                let slide = Vec3::new(-sense.flat_to.z, 0.0, sense.flat_to.x)
                    * m.side
                    * stats.speed
                    * sense.dt;
                if !self.advance(ctx, at, slide, m.sector, 0.8) {
                    m.side = -m.side;
                }
            }
            m.phase += sense.dt * 3.5;
        }
        at.y = m.ground + stats.height + m.phase.sin().abs() * 0.05;

        // The slow turn is the whole reason it can be beaten: the shield is wherever the body
        // is pointing, and the body takes its time about pointing anywhere.
        let error = wrap((-sense.flat_to.x).atan2(-sense.flat_to.z) - m.yaw);
        let turn = AEGIS_TURN * sense.pace * sense.dt;
        m.yaw = wrap(m.yaw + error.clamp(-turn, turn));
        let rotation = Quat::from_rotation_y(m.yaw);

        let muzzle = *at + Vec3::new(0.0, 0.45, 0.0);
        let engaged = sense.sight && sense.distance < AEGIS_RANGE && error.abs() < 0.2;
        if m.burst_left > 0 {
            if m.cooldown <= 0.0 {
                m.burst_left -= 1;
                m.cooldown = if m.burst_left == 0 {
                    stats.interval / sense.pace
                } else {
                    0.14
                };
                let direction = (chest - muzzle).normalize_or_zero();
                self.launch(
                    ctx,
                    muzzle + direction * 1.4,
                    direction,
                    stats.bolt_speed * sense.pace,
                    stats.damage,
                );
                self.sound_at(ctx, "bolt", 0.6, *at);
            }
        } else if m.windup > 0.0 {
            // Committed: the burst goes where it was pointing when the warning ran out.
            m.windup -= sense.dt;
            if m.windup <= 0.0 {
                m.windup = 0.0;
                m.burst_left = AEGIS_BURST;
            }
        } else if engaged && m.cooldown <= 0.0 {
            m.windup = WINDUP;
        }
        let swell = if m.burst_left > 0 {
            1.0
        } else if m.windup > 0.0 {
            1.0 - m.windup / WINDUP
        } else {
            0.0
        };
        (rotation, swell)
    }

    /// Whether an aegis turns a hit away. Its shield covers the arc in front of it, so anything
    /// that comes at its face does nothing at all - except a shot that found the eye above the
    /// slab, which is what the lance and a steady hand are for. A blast is not asked about: it
    /// goes round a shield the way a blast goes round everything.
    ///
    /// Dev mode never deflects. The scripted replays that prove a mission can be finished aim
    /// themselves at whatever is nearest, which means they aim at machines' centres, which
    /// means an aegis facing them would be immortal and the level unfinishable.
    pub(crate) fn deflected(
        &self,
        ctx: &Context<'_>,
        index: usize,
        from: Vec3,
        crit: bool,
    ) -> bool {
        let machine = &self.machines[index];
        if machine.kind != AEGIS || !machine.alive || crit || self.dev {
            return false;
        }
        let Some(transform) = ctx.transform_of(machine.root) else {
            return false;
        };
        let facing = Vec3::new(-machine.yaw.sin(), 0.0, -machine.yaw.cos());
        let towards = horizontal(from - transform.translation).normalize_or_zero();
        facing.dot(towards) > AEGIS_ARC
    }

    /// A hit the shield turned away: a spark off the slab, the sound of it, and the first time
    /// it happens, what to do about it.
    pub(crate) fn deflect(&mut self, ctx: &mut Context<'_>, at: Vec3) {
        self.spark(ctx, at, 14);
        self.sound_at(ctx, "aegis_deflect", 0.7, at);
        if !self.said_shield {
            self.said_shield = true;
            self.say("Its shield turns that aside - get behind it");
        }
    }

    // ----- The Overmind's beam -------------------------------------------------------------------

    /// How many of the tracer pool the player's own shots may use. A sweep takes the last of
    /// them for itself, so that a tracer is never being drawn by two things at once.
    pub(crate) fn tracer_pool(&self) -> usize {
        let all = self.handles.tracers.len();
        if self.beam_left > 0.0 {
            all.saturating_sub(BEAM_TRACERS).max(1)
        } else {
            all
        }
    }

    /// The beam, which only the Overmind has and only while its shell is shut: a long warning,
    /// and then a line at chest height that walks round the room. It is not a thing to outrun -
    /// it is a thing to be behind something for, and the raycast is what makes that true.
    pub(crate) fn run_beam(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if self.warden_phase != 1 {
            self.end_beam(ctx);
            return;
        }
        if self.beam_left > 0.0 {
            self.beam_left -= dt;
            if self.beam_left <= 0.0 {
                self.end_beam(ctx);
                return;
            }
            self.sweep_beam(ctx, dt);
            return;
        }
        if self.beam_charge > 0.0 {
            self.beam_charge -= dt;
            if self.beam_charge <= 0.0 {
                self.beam_charge = 0.0;
                self.beam_left = BEAM_SWEEP;
                // It starts its arc behind the player and walks it across them, so that the
                // warning is worth something: where it begins says where it is going.
                let core = self.core();
                let player = ctx.transform().translation;
                let bearing = (player.z - core.z).atan2(player.x - core.x);
                self.beam_from = bearing - BEAM_ARC.to_radians() * 0.5;
                // Nothing of the player's may be left running in the slots it is about to take.
                for index in self.tracer_pool()..self.handles.tracers.len() {
                    self.tracer_timers[index] = 0.0;
                }
                self.sound_at(ctx, "boss_beam", 0.95, core);
            }
            return;
        }
        self.beam_timer -= dt;
        if self.beam_timer <= 0.0 {
            self.beam_timer = BEAM_INTERVAL;
            self.beam_charge = BEAM_CHARGE;
            let core = self.core();
            self.sound_at(ctx, "boss_charge", 0.9, core);
            if !self.beam_said {
                self.beam_said = true;
                self.say("It is charging a beam - put something between you");
            }
        }
    }

    /// One frame of a sweep: where the beam is, what it hits, and what it costs to be in it.
    fn sweep_beam(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let core = self.core();
        let lair = self.boss_sector();
        let ground = self.level().sectors[lair].lo[1];
        let axis = Vec3::new(core.x, ground + BEAM_HEIGHT, core.z);
        let gone = 1.0 - (self.beam_left / BEAM_SWEEP).clamp(0.0, 1.0);
        let angle = self.beam_from + BEAM_ARC.to_radians() * gone;
        let direction = Vec3::new(angle.cos(), 0.0, angle.sin());
        // The beam turns about the core's axis, but it does not begin there: a core sits in
        // something, and at chest height that something is solid. A line that starts inside it
        // is a line that stops at once, hits nothing and cannot be hidden from - so the beam
        // leaves its housing first, and everything about it is measured from where it leaves.
        let origin = axis + direction * BEAM_START;

        // Where it stops: the first wall it meets, or the end of its reach.
        let reach = BEAM_RANGE - BEAM_START;
        let wall = ctx.raycast_layers(origin, direction, reach, None, LayerMask(self.world_mask));
        let end = wall.map_or(origin + direction * reach, |hit| hit.point);

        // Two of the tracer pool draw it: the line itself, and the stem that says where it is
        // coming from, since the core hangs well above the height the beam runs at.
        let pool = self.handles.tracers.len();
        self.stretch(ctx, pool - 1, origin, end, 0.26);
        self.stretch(ctx, pool - 2, core, origin, 0.14);
        self.beam_drawn = true;

        let player = ctx.transform().translation;
        let chest = player + Vec3::new(0.0, 0.35, 0.0);
        let to = chest - axis;
        let range = to.length();
        let bearing = to.z.atan2(to.x);
        let inside = range < BEAM_RANGE
            && range > BEAM_START
            && wrap(bearing - angle).abs() < BEAM_HALF_ANGLE.to_radians()
            && self.sees(ctx, origin, chest);
        if inside {
            // The same continuous burn a hazard is: there is no one moment to make a noise
            // about and no direction to point an arrow at - it is simply on you.
            self.burn_player(ctx, BEAM_DAMAGE * dt);
            self.shake = self.shake.max(0.4);
        }
    }

    /// Draws one of the tracer entities as a bar between two points.
    fn stretch(&self, ctx: &mut Context<'_>, index: usize, from: Vec3, to: Vec3, width: f32) {
        let length = from.distance(to).max(0.1);
        ctx.set_transform_of(
            self.handles.tracers[index],
            &Transform {
                translation: (from + to) * 0.5,
                rotation: facing(to - from),
                scale: Vec3::new(width, width, length),
            },
        );
    }

    /// Puts a sweep away, whether it ran out or the fight moved on under it. Only a sweep that
    /// was drawn is put away: the rest of the time those two are the player's to shoot with,
    /// and parking them every frame would rub out every other tracer of theirs.
    pub(crate) fn end_beam(&mut self, ctx: &mut Context<'_>) {
        if self.beam_drawn {
            self.beam_drawn = false;
            for index in self.handles.tracers.len() - BEAM_TRACERS..self.handles.tracers.len() {
                let tracer = self.handles.tracers[index];
                ctx.set_transform_of(tracer, &moved(ctx, tracer, Vec3::new(0.0, PARK_Y, 4.0)));
                self.tracer_timers[index] = 0.0;
            }
        }
        self.beam_left = 0.0;
        self.beam_charge = 0.0;
    }

    // ----- What the Overmind calls up ------------------------------------------------------------

    /// The guard the Overmind calls when its shell shuts. What it sends is worse every cycle:
    /// a cloud of mites first, then the things that close, then the things that take work.
    /// Whatever the level's pool has none of is simply not sent - `spawn_machine` sees to that.
    pub(crate) fn summon_guard(&mut self, ctx: &mut Context<'_>, lair: usize, core: Vec3) {
        let ground = self.level().sectors[lair].lo[1];
        let guard = |x: f32, z: f32| Vec3::new(core.x + x, ground, core.z + z);
        let cycle = self.warden_cycles;
        if cycle == 1 {
            for k in 0..6 {
                let angle = k as f32 / 6.0 * std::f32::consts::TAU;
                self.spawn_machine(ctx, lair, MITE, guard(angle.cos() * 9.0, angle.sin() * 9.0));
            }
            return;
        }
        self.spawn_machine(ctx, lair, CRAWLER, guard(-13.0, 0.0));
        self.spawn_machine(ctx, lair, CRAWLER, guard(13.0, 0.0));
        self.spawn_machine(ctx, lair, SCOUT, guard(-10.0, 6.0));
        self.spawn_machine(ctx, lair, SCOUT, guard(10.0, -6.0));
        if cycle >= 3 {
            self.spawn_machine(ctx, lair, AEGIS, guard(0.0, 12.0));
            self.spawn_machine(ctx, lair, STALKER, guard(0.0, -12.0));
        }
    }

    /// Whether the Overmind has been worn down past the share it was holding something back
    /// for. Said once, heard once, and from then on it is simply faster.
    pub(crate) fn check_rage(&mut self, ctx: &mut Context<'_>, core: Vec3) {
        if !self.overmind()
            || self.enraged
            || self.warden_health > self.boss_health() * ENRAGE_SHARE
        {
            return;
        }
        self.enraged = true;
        self.sound_at(ctx, "boss_roar", 1.0, core);
        self.announce("THE OVERMIND RAGES", "It has stopped holding back.");
    }
}
