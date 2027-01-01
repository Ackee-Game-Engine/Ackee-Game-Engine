//! From parts to numbers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ackee_core::math::{Quat, Vec3};
use ackee_core::mathf::quat_from_euler;
use ackee_scene::assembly::{AssemblyDesc, Change, CurveChange, MAX_DEPTH, PartDesc};
use ackee_scene::vehicle::VehicleDesc;
use ackee_vehicle::curve;

use crate::{Engine, engine, setup};

/// The parts an assembly names, by file. One that is not here could not be read.
pub type Parts = BTreeMap<String, Arc<PartDesc>>;

/// Where something is on an assembly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub at: Vec3,
    pub rotation: Quat,
}

/// A place of an assembly, with a part on it or without.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub spot: Spot,
    pub takes: Vec<String>,
    pub needed: bool,
    /// The part on it, by its number in the assembly.
    pub part: Option<usize>,
}

impl Place {
    /// Whether a part goes here.
    pub fn fits(&self, part: &PartDesc) -> bool {
        self.takes.is_empty()
            || (self.takes.iter()).any(|t| *t == part.kind || part.fits.contains(t))
    }
}

/// What the parts do to one number.
#[derive(Debug, Clone, PartialEq)]
pub struct Tuned {
    set: Option<f32>,
    add: f32,
    times: f32,
    /// In place of all that.
    pub tune: Option<f32>,
    /// Between what it may be tuned, where it may.
    pub bounds: Option<[f32; 2]>,
    /// What wear and failing do to it after, each by a share.
    worn: Vec<(Change, f32)>,
}

impl Default for Tuned {
    fn default() -> Self {
        Self {
            set: None,
            add: 0.0,
            times: 1.0,
            tune: None,
            bounds: None,
            worn: Vec::new(),
        }
    }
}

impl Tuned {
    fn take(&mut self, change: Change) {
        match change {
            Change::Set(v) => self.set = Some(v),
            Change::Add(v) => self.add += v,
            Change::Times(v) => self.times *= v,
        }
    }

    /// The number, where it would be `base` without any part.
    pub fn of(&self, base: f32) -> f32 {
        let own = (self.set.unwrap_or(base) + self.add) * self.times;
        (self.worn.iter()).fold(
            self.tune.unwrap_or(own),
            |now, (change, share)| match change {
                Change::Set(v) => now + (v - now) * share,
                Change::Add(v) => now + v * share,
                Change::Times(v) => now * (1.0 + (v - 1.0) * share),
            },
        )
    }
}

/// What an assembly comes to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Built {
    /// By where they are; the first part's own is empty.
    pub places: BTreeMap<String, Place>,
    /// What is done to each number that a part or the tuning names.
    pub changes: BTreeMap<String, Tuned>,
    /// The numbers themselves, with `mass` and what the engine gives.
    pub values: BTreeMap<String, f32>,
    pub curves: BTreeMap<String, Vec<[f32; 2]>>,
    /// Between what a curve may be tuned.
    pub curve_bounds: BTreeMap<String, [f32; 2]>,
    pub files: BTreeMap<String, String>,
    /// Kilograms, and where they are.
    pub mass: f32,
    pub centre: Vec3,
    pub engine: Option<Engine>,
}

fn turn(degrees: [f32; 3]) -> Quat {
    Quat::from_array(quat_from_euler(degrees.map(f32::to_radians))).normalize()
}

impl Built {
    /// Works out an assembly, and sets a vehicle up by it where there is one. Parts that are where
    /// no place is, or whose file could not be read, are left out; [`problems`](crate::problems)
    /// says so.
    pub fn new(desc: &AssemblyDesc, parts: &Parts, vehicle: Option<&mut VehicleDesc>) -> Self {
        let mut built = Self::default();
        built.places.insert(
            String::new(),
            Place {
                spot: Spot {
                    at: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                },
                takes: Vec::new(),
                needed: true,
                part: None,
            },
        );
        // In the order of their places, whatever order they were put on in: what a part is on comes
        // before it.
        let mut order: Vec<usize> = (0..desc.parts.len()).collect();
        order.sort_by(|a, b| desc.parts[*a].place.cmp(&desc.parts[*b].place));
        let mut curves: BTreeMap<String, Vec<&CurveChange>> = BTreeMap::new();
        let mut bounds: BTreeMap<String, [f32; 2]> = BTreeMap::new();
        let mut centre = Vec3::ZERO;
        for index in order {
            let fitted = &desc.parts[index];
            let Some(part) = parts.get(&fitted.part) else {
                continue;
            };
            let Some(place) = built.places.get_mut(&fitted.place) else {
                continue;
            };
            if place.part.is_some() {
                continue;
            }
            place.part = Some(index);
            let spot = place.spot;
            built.mass += part.mass;
            centre += (spot.at + spot.rotation * Vec3::from_array(part.centre)) * part.mass;
            if fitted.place.split('/').count() < MAX_DEPTH {
                for own in &part.places {
                    let path = match fitted.place.is_empty() {
                        true => own.name.clone(),
                        false => format!("{}/{}", fitted.place, own.name),
                    };
                    let place = Place {
                        spot: Spot {
                            at: spot.at + spot.rotation * Vec3::from_array(own.at),
                            rotation: (spot.rotation * turn(own.rotation)).normalize(),
                        },
                        takes: own.takes.clone(),
                        needed: own.needed,
                        part: None,
                    };
                    built.places.insert(path, place);
                }
            }
            for (name, change) in &part.values {
                (built.changes.entry(name.clone()).or_default()).take(*change);
            }
            for (name, change) in &part.curves {
                curves.entry(name.clone()).or_default().push(change);
            }
            for (name, file) in &part.files {
                built.files.insert(name.clone(), file.clone());
            }
            bounds.extend(part.tunes.iter().map(|(name, b)| (name.clone(), *b)));
            if let Some(wear) = &part.wear {
                let share = fitted.wear.clamp(0.0, 1.0);
                let worn = (wear.worn.iter().filter(|_| share > 0.0)).map(|(n, c)| (n, *c, share));
                let failed =
                    (wear.failed.iter().filter(|_| fitted.failed)).map(|(n, c)| (n, *c, 1.0));
                for (name, change, share) in worn.chain(failed) {
                    (built.changes.entry(name.clone()).or_default().worn).push((change, share));
                }
            }
        }
        if built.mass > 0.0 {
            built.centre = centre / built.mass;
        }

        let within = |name: &str, v: f32| match bounds.get(name) {
            Some(&[least, most]) => v.clamp(least, most),
            None => v,
        };
        for tune in &desc.tuning {
            built.changes.entry(tune.name.clone()).or_default().tune =
                Some(within(&tune.name, tune.value));
        }
        for (name, changes) in curves {
            built.curves.insert(name, joined(&changes));
        }
        for tune in &desc.curves {
            let points = (tune.points.iter()).map(|&[x, y]| [x, within(&tune.name, y)]);
            built.curves.insert(tune.name.clone(), points.collect());
        }
        for (name, b) in bounds {
            if built.curves.contains_key(&name) || engine::is_curve(&name) {
                built.curve_bounds.insert(name, b);
            } else {
                built.changes.entry(name).or_default().bounds = Some(b);
            }
        }

        for (name, change) in &built.changes {
            let base = engine::base(name).unwrap_or(0.0);
            built.values.insert(name.clone(), change.of(base));
        }
        // What is there besides the parts' own mass.
        built.mass = (built.mass + built.values.get("mass").copied().unwrap_or(0.0)).max(0.0);
        built.values.insert("mass".into(), built.mass);
        let has_engine = (built.changes.keys().chain(built.curves.keys()))
            .any(|name| name.starts_with("engine."));
        if has_engine {
            let engine = Engine::new(&built.values, &built.curves);
            let (torque, power) = engine.peaks();
            built
                .values
                .insert("engine.displacement".into(), engine.displacement());
            for (name, [rpm, value]) in [("torque", torque), ("power", power)] {
                built.values.insert(format!("engine.peak_{name}"), value);
                built.values.insert(format!("engine.peak_{name}_rpm"), rpm);
            }
            built.engine = Some(engine);
        }
        if let Some(vehicle) = vehicle {
            setup::apply(&mut built, vehicle);
        }
        built
    }

    /// Every name there is a number for, or that may be tuned.
    pub fn names(&self) -> Vec<&str> {
        let all: BTreeSet<&str> = self.values.keys().map(String::as_str).collect();
        all.into_iter().collect()
    }

    /// The part at a place.
    pub fn part_at(&self, place: &str) -> Option<usize> {
        self.places.get(place)?.part
    }
}

/// What several changes to a curve make of it, at every x that one of them has a point at.
fn joined(changes: &[&CurveChange]) -> Vec<[f32; 2]> {
    let set = changes.iter().rev().find_map(|change| match change {
        CurveChange::Set(points) => Some(&points[..]),
        _ => None,
    });
    let mut xs: Vec<f32> = (changes.iter())
        .filter(|c| !matches!(c, CurveChange::Set(_)))
        .flat_map(|change| change.points())
        .chain(set.into_iter().flatten())
        .map(|p| p[0])
        .collect();
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    let changed = |x: f32| {
        let of = |adds: bool| {
            changes.iter().filter_map(move |change| match change {
                CurveChange::Add(points) if adds => Some(curve(points, x)),
                CurveChange::Times(points) if !adds => Some(curve(points, x)),
                _ => None,
            })
        };
        // An empty curve is 1 everywhere, so that what multiplies one that nobody set does it.
        (curve(set.unwrap_or(&[]), x) + of(true).sum::<f32>()) * of(false).product::<f32>()
    };
    xs.into_iter().map(|x| [x, changed(x)]).collect()
}

/// Names what an assembly is: the same parts, with the same in their files, tuned the same give the
/// same number, however worn they are.
pub fn hash(desc: &AssemblyDesc, parts: &Parts) -> u64 {
    let mut lines: Vec<String> = (desc.parts.iter())
        .map(|fitted| {
            let part = (parts.get(&fitted.part)).and_then(|part| ron::to_string(&**part).ok());
            format!("part {:?} {}", fitted.place, part.unwrap_or_default())
        })
        .collect();
    lines.extend(
        (desc.tuning.iter()).map(|t| format!("tune {:?} {:08x}", t.name, t.value.to_bits())),
    );
    lines.extend(desc.curves.iter().map(|curve| {
        let points: Vec<u32> = curve.points.iter().flatten().map(|v| v.to_bits()).collect();
        format!("curve {:?} {points:x?}", curve.name)
    }));
    lines.sort_unstable();
    ackee_vfs::content_hash(lines.join("\n").as_bytes())
}
