//! Game rules and players (Phase 87d): a thin reference match — who plays, on which team, the
//! score, deaths and respawns, and the phases a match goes through — of the kind Unreal's game
//! mode and player state give every game.
//!
//! [`GameRules`] is data and arithmetic stepped on the fixed tick: players join (and are put on
//! the smallest team), score, are killed and wait to respawn; the match waits for enough
//! players, warms up, plays to a time or score limit and ends with a winner. It raises
//! [`RuleEvent`]s for the engine and gameplay to act on — a respawn is the engine spawning or
//! possessing a pawn. It is deliberately small: a game with other rules keeps its own and uses
//! the player states, possession and the state that survives scene changes alone.

use serde::{Deserialize, Serialize};

/// The suffix of a rules file.
pub const RULES_SUFFIX: &str = ".rules.ron";

/// `*.rules.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RulesDesc {
    /// Players needed before the warm-up starts.
    pub min_players: u32,
    /// Seconds of warm-up before play.
    pub warmup: f32,
    /// Seconds of play; none plays until the score limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<f32>,
    /// The score (a player's, or a team's with teams) that ends the match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score_limit: Option<i32>,
    /// Seconds a killed player waits to respawn.
    pub respawn_delay: f32,
    /// Points for a kill.
    pub kill_score: i32,
    /// The teams, in order; none is every player for themselves.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<String>,
    /// A prefab the engine spawns as a player's pawn when they respawn, at the next player
    /// start (entities tagged `Rules.PlayerStart`); none leaves spawning to gameplay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pawn: Option<String>,
}

impl Default for RulesDesc {
    fn default() -> Self {
        Self {
            min_players: 1,
            warmup: 0.0,
            time_limit: None,
            score_limit: None,
            respawn_delay: 3.0,
            kill_score: 1,
            teams: Vec::new(),
            pawn: None,
        }
    }
}

impl RulesDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        let desc: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        let ok = |v: f32| v.is_finite() && v >= 0.0;
        if !ok(desc.warmup) || !ok(desc.respawn_delay) || desc.time_limit.is_some_and(|t| !ok(t)) {
            return Err("times can't be negative".into());
        }
        Ok(desc)
    }
}

/// Where a match is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchPhase {
    /// For enough players.
    #[default]
    Waiting,
    Warmup,
    Playing,
    Ended,
}

impl MatchPhase {
    pub fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Warmup => "warmup",
            Self::Playing => "playing",
            Self::Ended => "ended",
        }
    }
}

/// One player: who they are, their team and how they are doing. Survives scene changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerState {
    /// From 0, in join order; never reused in a match.
    pub id: u32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    pub score: i32,
    pub kills: u32,
    pub deaths: u32,
    pub alive: bool,
    /// Seconds until they respawn, while dead.
    pub respawn_in: f32,
}

/// Who won.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Winner {
    Player(u32),
    Team(String),
    /// Level at the top.
    Draw,
}

/// Something the rules decided this step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuleEvent {
    Joined(u32),
    Left(u32),
    Phase(MatchPhase),
    /// A player is to be given a pawn again.
    Respawn(u32),
    Ended(Winner),
}

/// A match.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GameRules {
    pub desc: RulesDesc,
    pub phase: MatchPhase,
    /// Seconds in the phase.
    pub phase_time: f32,
    pub players: Vec<PlayerState>,
    next_id: u32,
    #[serde(skip)]
    events: Vec<RuleEvent>,
    pub winner: Option<Winner>,
}

impl GameRules {
    pub fn new(desc: RulesDesc) -> Self {
        Self {
            desc,
            ..Self::default()
        }
    }

    fn set_phase(&mut self, phase: MatchPhase) {
        self.phase = phase;
        self.phase_time = 0.0;
        self.events.push(RuleEvent::Phase(phase));
    }

    /// A player joins, on the team with fewest players (the first of equals); their id. They
    /// start alive.
    pub fn join(&mut self, name: &str) -> u32 {
        let team = self
            .desc
            .teams
            .iter()
            .min_by_key(|team| {
                self.players
                    .iter()
                    .filter(|p| p.team.as_deref() == Some(team.as_str()))
                    .count()
            })
            .cloned();
        let id = self.next_id;
        self.next_id += 1;
        self.players.push(PlayerState {
            id,
            name: name.to_owned(),
            team,
            score: 0,
            kills: 0,
            deaths: 0,
            alive: true,
            respawn_in: 0.0,
        });
        self.events.push(RuleEvent::Joined(id));
        id
    }

    /// A player leaves. Whether they were there.
    pub fn leave(&mut self, id: u32) -> bool {
        let before = self.players.len();
        self.players.retain(|p| p.id != id);
        let left = self.players.len() != before;
        if left {
            self.events.push(RuleEvent::Left(id));
        }
        left
    }

    pub fn player(&self, id: u32) -> Option<&PlayerState> {
        self.players.iter().find(|p| p.id == id)
    }

    pub fn player_mut(&mut self, id: u32) -> Option<&mut PlayerState> {
        self.players.iter_mut().find(|p| p.id == id)
    }

    /// Adds points to a player, while the match is played. Whether it counted.
    pub fn add_score(&mut self, id: u32, points: i32) -> bool {
        if self.phase != MatchPhase::Playing {
            return false;
        }
        match self.player_mut(id) {
            Some(player) => {
                player.score += points;
                true
            }
            None => false,
        }
    }

    /// `victim` was killed, by `by` when a player did it (not themselves, not a teammate, for
    /// the points). Whether the victim was alive.
    pub fn killed(&mut self, victim: u32, by: Option<u32>) -> bool {
        let delay = self.desc.respawn_delay;
        let Some(player) = self.player_mut(victim) else {
            return false;
        };
        if !player.alive {
            return false;
        }
        player.alive = false;
        player.deaths += 1;
        player.respawn_in = delay;
        let victim_team = player.team.clone();
        if let Some(killer) = by.filter(|k| *k != victim) {
            let points = self.desc.kill_score;
            let playing = self.phase == MatchPhase::Playing;
            if let Some(killer) = self.player_mut(killer) {
                let teammate = victim_team.is_some() && killer.team == victim_team;
                if !teammate {
                    killer.kills += 1;
                    if playing {
                        killer.score += points;
                    }
                }
            }
        }
        true
    }

    /// A team's score: its players' together.
    pub fn team_score(&self, team: &str) -> i32 {
        self.players
            .iter()
            .filter(|p| p.team.as_deref() == Some(team))
            .map(|p| p.score)
            .sum()
    }

    /// Who leads: the highest score (a team's with teams), or a draw between equals.
    pub fn leader(&self) -> Winner {
        if self.desc.teams.is_empty() {
            let best = self.players.iter().map(|p| p.score).max();
            let leaders: Vec<u32> = self
                .players
                .iter()
                .filter(|p| Some(p.score) == best)
                .map(|p| p.id)
                .collect();
            match leaders.as_slice() {
                [one] => Winner::Player(*one),
                _ => Winner::Draw,
            }
        } else {
            let best = self.desc.teams.iter().map(|t| self.team_score(t)).max();
            let leaders: Vec<&String> = self
                .desc
                .teams
                .iter()
                .filter(|t| Some(self.team_score(t)) == best)
                .collect();
            match leaders.as_slice() {
                [one] => Winner::Team((*one).clone()),
                _ => Winner::Draw,
            }
        }
    }

    fn score_reached(&self) -> bool {
        let Some(limit) = self.desc.score_limit else {
            return false;
        };
        if self.desc.teams.is_empty() {
            self.players.iter().any(|p| p.score >= limit)
        } else {
            self.desc.teams.iter().any(|t| self.team_score(t) >= limit)
        }
    }

    /// One fixed step: phases, limits and respawns, players in id order.
    pub fn step(&mut self, seconds: f32) {
        self.phase_time += seconds;
        match self.phase {
            MatchPhase::Waiting => {
                if self.players.len() as u32 >= self.desc.min_players.max(1) {
                    self.set_phase(MatchPhase::Warmup);
                }
            }
            MatchPhase::Warmup => {
                if (self.players.len() as u32) < self.desc.min_players.max(1) {
                    self.set_phase(MatchPhase::Waiting);
                } else if self.phase_time >= self.desc.warmup {
                    for player in &mut self.players {
                        player.score = 0;
                        player.kills = 0;
                        player.deaths = 0;
                    }
                    self.set_phase(MatchPhase::Playing);
                }
            }
            MatchPhase::Playing => {
                let out_of_time = self.desc.time_limit.is_some_and(|t| self.phase_time >= t);
                if out_of_time || self.score_reached() {
                    let winner = self.leader();
                    self.winner = Some(winner.clone());
                    self.set_phase(MatchPhase::Ended);
                    self.events.push(RuleEvent::Ended(winner));
                }
            }
            MatchPhase::Ended => {}
        }
        if self.phase == MatchPhase::Ended {
            return;
        }
        let mut respawns = Vec::new();
        for player in &mut self.players {
            if player.alive {
                continue;
            }
            player.respawn_in -= seconds;
            if player.respawn_in <= 0.0 {
                player.respawn_in = 0.0;
                player.alive = true;
                respawns.push(player.id);
            }
        }
        self.events
            .extend(respawns.into_iter().map(RuleEvent::Respawn));
    }

    /// What happened since the last call, in order.
    pub fn take_events(&mut self) -> Vec<RuleEvent> {
        std::mem::take(&mut self.events)
    }

    /// Starts the match again with the same players, scores cleared.
    pub fn restart(&mut self) {
        for player in &mut self.players {
            player.score = 0;
            player.kills = 0;
            player.deaths = 0;
            player.alive = true;
            player.respawn_in = 0.0;
        }
        self.winner = None;
        self.set_phase(MatchPhase::Waiting);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> GameRules {
        GameRules::new(RulesDesc::parse(text).unwrap())
    }

    #[test]
    fn a_match_waits_warms_up_plays_and_ends_on_the_score() {
        let mut game =
            rules("(min_players: 2, warmup: 1.0, score_limit: Some(2), respawn_delay: 0.5)");
        let ada = game.join("Ada");
        game.step(0.25);
        assert_eq!(game.phase, MatchPhase::Waiting);
        let bo = game.join("Bo");
        game.step(0.25);
        assert_eq!(game.phase, MatchPhase::Warmup);
        assert!(!game.add_score(ada, 5), "not while warming up");
        for _ in 0..4 {
            game.step(0.25);
        }
        assert_eq!(game.phase, MatchPhase::Playing);
        assert!(game.killed(bo, Some(ada)));
        assert!(!game.killed(bo, Some(ada)), "dead already");
        game.step(0.25);
        assert!(!game.player(bo).unwrap().alive);
        game.step(0.25);
        assert!(game.player(bo).unwrap().alive);
        game.killed(bo, Some(ada));
        game.step(0.25);
        assert_eq!(game.phase, MatchPhase::Ended);
        assert_eq!(game.winner, Some(Winner::Player(ada)));
        let events = game.take_events();
        assert!(events.contains(&RuleEvent::Respawn(bo)));
        assert_eq!(events.last(), Some(&RuleEvent::Ended(Winner::Player(ada))));
        assert_eq!(game.player(bo).unwrap().deaths, 2);
    }

    #[test]
    fn teams_are_filled_evenly_and_teammates_score_nothing() {
        let mut game = rules(r#"(teams: ["Red", "Blue"], time_limit: Some(1.0))"#);
        let ids: Vec<u32> = ["a", "b", "c"].iter().map(|n| game.join(n)).collect();
        let teams: Vec<Option<&str>> = ids
            .iter()
            .map(|id| game.player(*id).unwrap().team.as_deref())
            .collect();
        assert_eq!(teams, [Some("Red"), Some("Blue"), Some("Red")]);
        game.step(0.0);
        game.step(0.0);
        assert_eq!(game.phase, MatchPhase::Playing);
        game.killed(ids[2], Some(ids[0]));
        assert_eq!(game.team_score("Red"), 0, "a teammate");
        game.killed(ids[1], Some(ids[0]));
        assert_eq!(game.team_score("Red"), 1);
        for _ in 0..4 {
            game.step(0.25);
        }
        assert_eq!(game.winner, Some(Winner::Team("Red".into())));
        game.restart();
        assert_eq!(game.phase, MatchPhase::Waiting);
        assert_eq!(game.team_score("Red"), 0);
    }

    #[test]
    fn rules_round_trip_and_replay_the_same() {
        let run = || {
            let mut game = rules("(score_limit: Some(3), respawn_delay: 0.1)");
            let a = game.join("a");
            let b = game.join("b");
            let mut log = Vec::new();
            for step in 0..120 {
                if step % 17 == 5 {
                    game.killed(
                        if step % 2 == 0 { a } else { b },
                        Some(if step % 2 == 0 { b } else { a }),
                    );
                }
                game.step(1.0 / 60.0);
                log.extend(game.take_events());
            }
            (ron::to_string(&game).unwrap(), log)
        };
        let (first, log) = run();
        assert_eq!((first.clone(), log.clone()), run());
        assert!(log.iter().any(|e| matches!(e, RuleEvent::Ended(_))));
        let back: GameRules = ron::from_str(&first).unwrap();
        assert_eq!(ron::to_string(&back).unwrap(), first);
    }
}
