//! A stand-in for a city block's building, for room and portal culling (ADR 0064): storeys of
//! rooms in a grid, each furnished with a few boxes and spheres, lit by two spot lights under
//! its ceiling (one shadowed, one drawing a beam in the fog) and a lamp on its table. Rooms are
//! joined by doors, open or shut; the facade has a window a room and a street door; a hatch
//! joins each storey to the one below. The walls, the floor slabs and the street are outside
//! every room, as a building's shell is.
//!
//! Shared by `tests/rooms.rs` and `examples/room_block.rs` (`#[path]`), so the test and the
//! measurement are the same building.

#![allow(dead_code)]

use ackee_asset::MeshData;
use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{
    Camera, DirectionalLight, GpuMesh, Material, MaterialDesc, MeshRenderer, PointLight, Portal,
    Renderer, Room, SpotLight,
};
use ackee_scene::Transform;

/// A room's inside, in metres: width (x), height (y), depth (z).
pub const ROOM: Vec3 = Vec3::new(6.0, 3.0, 6.0);
/// Walls and floor slabs.
pub const WALL: f32 = 0.2;
pub const SLAB: f32 = 0.3;

#[derive(Debug, Clone)]
pub struct BlockOptions {
    pub floors: usize,
    /// Rooms along x and along z on every storey.
    pub columns: usize,
    pub rows: usize,
    /// Furniture a room.
    pub props: usize,
    /// Whether the rooms have their lights.
    pub lights: bool,
    /// Whether the sun casts shadows.
    pub sun_shadows: bool,
    /// Which interior doors are open, by their index in [`Block::doors`].
    pub door_open: fn(usize) -> bool,
    /// Rooms whose contents are built; `None` builds every room's. The shell is always built.
    pub only_rooms: Option<Vec<usize>>,
}

impl Default for BlockOptions {
    fn default() -> Self {
        Self {
            floors: 9,
            columns: 4,
            rows: 3,
            props: 10,
            lights: true,
            sun_shadows: true,
            door_open: |index| index % 3 != 0,
            only_rooms: None,
        }
    }
}

pub struct Block {
    pub world: World,
    pub camera: Entity,
    /// Rooms, storey by storey, row by row, column by column.
    pub rooms: Vec<Entity>,
    /// The interior doors' portals, and their leaves (drawn while shut).
    pub doors: Vec<(Entity, Entity)>,
    /// The windows' and the street door's portals.
    pub windows: Vec<Entity>,
    /// Each room's lights and furniture.
    pub lights: Vec<Vec<Entity>>,
    pub furniture: Vec<Vec<Entity>>,
    pub options: BlockOptions,
}

impl Block {
    pub fn room_index(&self, floor: usize, row: usize, column: usize) -> usize {
        (floor * self.options.rows + row) * self.options.columns + column
    }

    /// The middle of a room's floor.
    pub fn room_floor(&self, floor: usize, row: usize, column: usize) -> Vec3 {
        room_floor(floor, row, column)
    }

    /// Opens or shuts an interior door: its portal and its leaf.
    pub fn set_door(&mut self, index: usize, open: bool) {
        let (portal, leaf) = self.doors[index];
        self.world.get_mut::<Portal>(portal).unwrap().open = open;
        self.world
            .get_mut::<ackee_render::Visibility>(leaf)
            .unwrap()
            .visible = !open;
    }

    /// Puts the camera at `eye`, looking at `target`.
    pub fn look(&mut self, eye: Vec3, target: Vec3) {
        *self.world.get_mut::<Transform>(self.camera).unwrap() =
            Transform::from_translation(eye).looking_at(target, Vec3::Y);
    }
}

/// The middle of a room's floor.
pub fn room_floor(floor: usize, row: usize, column: usize) -> Vec3 {
    Vec3::new(
        WALL + column as f32 * (ROOM.x + WALL) + ROOM.x * 0.5,
        floor as f32 * (ROOM.y + SLAB) + SLAB,
        WALL + row as f32 * (ROOM.z + WALL) + ROOM.z * 0.5,
    )
}

/// A small deterministic generator (xorshift), so the block is the same every run.
struct Random(u64);

impl Random {
    fn range(&mut self, min: f32, max: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        min + (max - min) * ((self.0 >> 40) as f32 / (1u64 << 24) as f32)
    }
}

struct Kit {
    cube: Handle<GpuMesh>,
    sphere: Handle<GpuMesh>,
    wall: Handle<Material>,
    furniture: [Handle<Material>; 5],
    street: Handle<Material>,
    door: Handle<Material>,
}

fn solid(world: &mut World, kit: &Kit, min: Vec3, max: Vec3, material: Handle<Material>) -> Entity {
    let size = (max - min).max(Vec3::splat(1e-3));
    world.spawn_bundle((
        Transform::from_translation((min + max) * 0.5).with_scale(size),
        MeshRenderer {
            mesh: kit.cube,
            material,
        },
    ))
}

/// A wall between `a` and `b` along one axis (x when `along_x`), `WALL` thick about `at` on
/// the other, from `bottom` up a storey, with an opening of (width, sill, top) in its middle.
#[allow(clippy::too_many_arguments)]
fn wall(
    world: &mut World,
    kit: &Kit,
    along_x: bool,
    a: f32,
    b: f32,
    at: f32,
    bottom: f32,
    opening: Option<(f32, f32, f32)>,
) {
    let top = bottom + ROOM.y;
    let piece = |world: &mut World, from: f32, to: f32, low: f32, high: f32| {
        let (min, max) = match along_x {
            true => (
                Vec3::new(from, low, at - WALL * 0.5),
                Vec3::new(to, high, at + WALL * 0.5),
            ),
            false => (
                Vec3::new(at - WALL * 0.5, low, from),
                Vec3::new(at + WALL * 0.5, high, to),
            ),
        };
        solid(world, kit, min, max, kit.wall);
    };
    match opening {
        None => piece(world, a, b, bottom, top),
        Some((width, sill, head)) => {
            let middle = (a + b) * 0.5;
            let (left, right) = (middle - width * 0.5, middle + width * 0.5);
            piece(world, a, left, bottom, top);
            piece(world, right, b, bottom, top);
            if sill > 0.0 {
                piece(world, left, right, bottom, bottom + sill);
            }
            piece(world, left, right, bottom + head, top);
        }
    }
}

/// A portal in a wall's opening, facing +x (a wall along z) or +z (a wall along x).
fn portal(world: &mut World, centre: Vec3, along_x: bool, size: [f32; 2], open: bool) -> Entity {
    let rotation = match along_x {
        true => Quat::IDENTITY,
        false => Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
    };
    world.spawn_bundle((
        Transform {
            translation: centre,
            rotation,
            ..Default::default()
        },
        Portal { size, open },
    ))
}

pub fn build(renderer: &mut Renderer, options: BlockOptions) -> Block {
    let material = |renderer: &mut Renderer, base_color: [f32; 4], roughness: f32| {
        renderer.create_material(MaterialDesc {
            base_color,
            roughness,
            ..Default::default()
        })
    };
    let kit = Kit {
        cube: renderer.upload_mesh(&MeshData::cube(1.0)),
        sphere: renderer.upload_mesh(&MeshData::sphere(0.5, 16, 8)),
        wall: material(renderer, [0.62, 0.6, 0.56, 1.0], 0.9),
        furniture: [
            material(renderer, [0.45, 0.3, 0.2, 1.0], 0.6),
            material(renderer, [0.2, 0.35, 0.5, 1.0], 0.8),
            material(renderer, [0.7, 0.68, 0.6, 1.0], 0.4),
            material(renderer, [0.25, 0.45, 0.2, 1.0], 0.9),
            material(renderer, [0.6, 0.15, 0.12, 1.0], 0.5),
        ],
        street: material(renderer, [0.3, 0.3, 0.32, 1.0], 0.95),
        door: material(renderer, [0.35, 0.22, 0.12, 1.0], 0.7),
    };
    let mut world = World::new();
    let size = Vec3::new(
        WALL + options.columns as f32 * (ROOM.x + WALL),
        options.floors as f32 * (ROOM.y + SLAB) + SLAB,
        WALL + options.rows as f32 * (ROOM.z + WALL),
    );
    let camera = world.spawn_bundle((
        Transform::from_xyz(size.x * 0.5, 1.7, -18.0).looking_at(size * 0.5, Vec3::Y),
        Camera {
            far: 400.0,
            clear_color: [0.1, 0.12, 0.16, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -0.45, 0.7), Vec3::Y),
        DirectionalLight {
            intensity: 2.0,
            shadows: options.sun_shadows,
            ambient: [0.03, 0.03, 0.035],
            ..Default::default()
        },
    ));
    // The street: a slab around the block, and a few things standing in it.
    solid(
        &mut world,
        &kit,
        Vec3::new(-40.0, -0.2, -40.0),
        Vec3::new(size.x + 40.0, 0.0, size.z + 40.0),
        kit.street,
    );
    for i in 0..8 {
        let x = -6.0 + i as f32 * (size.x + 12.0) / 7.0;
        solid(
            &mut world,
            &kit,
            Vec3::new(x, 0.0, -4.0),
            Vec3::new(x + 0.3, 3.5, -3.7),
            kit.furniture[2],
        );
    }

    // Floor slabs, the hatch cut out of each above the ground's: a metre and a half square in
    // the corner of the first room.
    let hatch_min = Vec3::new(WALL + 0.3, 0.0, WALL + 0.3);
    let hatch_max = hatch_min + Vec3::new(1.5, 0.0, 1.5);
    for floor in 0..=options.floors {
        let y = floor as f32 * (ROOM.y + SLAB);
        let (low, high) = (y, y + SLAB);
        let cut = floor > 0 && floor < options.floors;
        if !cut {
            solid(
                &mut world,
                &kit,
                Vec3::new(0.0, low, 0.0),
                Vec3::new(size.x, high, size.z),
                kit.wall,
            );
            continue;
        }
        let pieces = [
            (
                Vec3::new(0.0, low, 0.0),
                Vec3::new(hatch_min.x, high, size.z),
            ),
            (
                Vec3::new(hatch_max.x, low, 0.0),
                Vec3::new(size.x, high, size.z),
            ),
            (
                Vec3::new(hatch_min.x, low, 0.0),
                Vec3::new(hatch_max.x, high, hatch_min.z),
            ),
            (
                Vec3::new(hatch_min.x, low, hatch_max.z),
                Vec3::new(hatch_max.x, high, size.z),
            ),
        ];
        for (min, max) in pieces {
            solid(&mut world, &kit, min, max, kit.wall);
        }
    }

    let mut rooms = Vec::new();
    let mut doors = Vec::new();
    let mut windows = Vec::new();
    let mut lights = Vec::new();
    let mut furniture = Vec::new();
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let door = (1.0, 0.0, 2.1);
    let window = (2.0, 0.9, 2.4);
    for floor in 0..options.floors {
        let bottom = floor as f32 * (ROOM.y + SLAB) + SLAB;
        // Walls along x: the front facade (z = 0), the rows' partitions, the back facade.
        for line in 0..=options.rows {
            let z = line as f32 * (ROOM.z + WALL) + WALL * 0.5;
            let facade = line == 0 || line == options.rows;
            for column in 0..options.columns {
                let a = WALL + column as f32 * (ROOM.x + WALL);
                let street_door = floor == 0 && line == 0 && column == 0;
                let opening = match (facade, street_door) {
                    (true, true) => Some(door),
                    (true, false) => Some(window),
                    (false, _) => Some(door),
                };
                wall(&mut world, &kit, true, a, a + ROOM.x, z, bottom, opening);
                let (width, sill, head) = opening.unwrap();
                let centre = Vec3::new(a + ROOM.x * 0.5, bottom + (sill + head) * 0.5, z);
                let size = [width, head - sill];
                if facade {
                    windows.push(portal(&mut world, centre, true, size, true));
                } else {
                    let open = (options.door_open)(doors.len());
                    let portal = portal(&mut world, centre, true, size, open);
                    let leaf = door_leaf(&mut world, &kit, centre, true, size, open);
                    doors.push((portal, leaf));
                }
            }
        }
        // Walls along z: the side facades (x = 0 and the far end) and the columns' partitions.
        for line in 0..=options.columns {
            let x = line as f32 * (ROOM.x + WALL) + WALL * 0.5;
            let facade = line == 0 || line == options.columns;
            for row in 0..options.rows {
                let a = WALL + row as f32 * (ROOM.z + WALL);
                let opening = match facade {
                    true => Some(window),
                    false => Some(door),
                };
                wall(&mut world, &kit, false, a, a + ROOM.z, x, bottom, opening);
                let (width, sill, head) = opening.unwrap();
                let centre = Vec3::new(x, bottom + (sill + head) * 0.5, a + ROOM.z * 0.5);
                let size = [width, head - sill];
                if facade {
                    windows.push(portal(&mut world, centre, false, size, true));
                } else {
                    let open = (options.door_open)(doors.len());
                    let portal = portal(&mut world, centre, false, size, open);
                    let leaf = door_leaf(&mut world, &kit, centre, false, size, open);
                    doors.push((portal, leaf));
                }
            }
        }
        // The posts where walls meet.
        for i in 0..=options.columns {
            for j in 0..=options.rows {
                let at = Vec3::new(
                    i as f32 * (ROOM.x + WALL),
                    bottom,
                    j as f32 * (ROOM.z + WALL),
                );
                solid(
                    &mut world,
                    &kit,
                    at,
                    at + Vec3::new(WALL, ROOM.y, WALL),
                    kit.wall,
                );
            }
        }
        // The hatch up from the storey below.
        if floor > 0 {
            let centre = Vec3::new(
                (hatch_min.x + hatch_max.x) * 0.5,
                bottom - SLAB * 0.5,
                (hatch_min.z + hatch_max.z) * 0.5,
            );
            world.spawn_bundle((
                Transform {
                    translation: centre,
                    rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                    ..Default::default()
                },
                Portal {
                    size: [1.5, 1.5],
                    open: true,
                },
            ));
        }
        for row in 0..options.rows {
            for column in 0..options.columns {
                let index = rooms.len();
                let floor_at = room_floor(floor, row, column);
                let centre = floor_at + Vec3::Y * (ROOM.y * 0.5);
                rooms.push(world.spawn_bundle((
                    Transform::from_translation(centre),
                    Room {
                        half_extents: ROOM * 0.5,
                        offset: Vec3::ZERO,
                    },
                )));
                let built = options
                    .only_rooms
                    .as_ref()
                    .is_none_or(|only| only.contains(&index));
                let mut own_lights = Vec::new();
                let mut own_furniture = Vec::new();
                if built {
                    furnish(
                        &mut world,
                        &kit,
                        &mut random,
                        floor_at,
                        options.props,
                        &mut own_furniture,
                    );
                    if options.lights {
                        light(&mut world, floor_at, &mut own_lights);
                    }
                }
                lights.push(own_lights);
                furniture.push(own_furniture);
            }
        }
    }
    Block {
        world,
        camera,
        rooms,
        doors,
        windows,
        lights,
        furniture,
        options,
    }
}

/// A door's leaf, drawn while it is shut: a board in the wall's opening.
fn door_leaf(
    world: &mut World,
    kit: &Kit,
    centre: Vec3,
    along_x: bool,
    size: [f32; 2],
    open: bool,
) -> Entity {
    let half = match along_x {
        true => Vec3::new(size[0] * 0.5, size[1] * 0.5, 0.03),
        false => Vec3::new(0.03, size[1] * 0.5, size[0] * 0.5),
    };
    let leaf = solid(world, kit, centre - half, centre + half, kit.door);
    let _ = world.insert(leaf, ackee_render::Visibility { visible: !open });
    leaf
}

fn furnish(
    world: &mut World,
    kit: &Kit,
    random: &mut Random,
    floor: Vec3,
    count: usize,
    out: &mut Vec<Entity>,
) {
    let inner = ROOM * 0.5 - Vec3::splat(0.6);
    for i in 0..count {
        let material = kit.furniture[i % kit.furniture.len()];
        let at = floor
            + Vec3::new(
                random.range(-inner.x, inner.x),
                0.0,
                random.range(-inner.z, inner.z),
            );
        let entity = match i % 4 {
            // A table, a chair, a shelf: boxes standing on the floor.
            0 => solid(
                world,
                kit,
                at - Vec3::new(0.8, 0.0, 0.45),
                at + Vec3::new(0.8, 0.75, 0.45),
                material,
            ),
            1 => solid(
                world,
                kit,
                at - Vec3::new(0.25, 0.0, 0.25),
                at + Vec3::new(0.25, 0.9, 0.25),
                material,
            ),
            2 => solid(
                world,
                kit,
                at - Vec3::new(0.5, 0.0, 0.2),
                at + Vec3::new(0.5, 1.9, 0.2),
                material,
            ),
            // A pot, a globe: a sphere.
            _ => {
                let radius = random.range(0.2, 0.45);
                world.spawn_bundle((
                    Transform::from_translation(at + Vec3::Y * radius)
                        .with_scale(Vec3::splat(radius * 2.0)),
                    MeshRenderer {
                        mesh: kit.sphere,
                        material,
                    },
                ))
            }
        };
        out.push(entity);
    }
}

/// Two spot lights under the ceiling pointing down, the first shadowed and the second drawing a
/// beam in the fog, and a lamp over the middle of the room: all reaching no further than its
/// walls and its floor.
fn light(world: &mut World, floor: Vec3, out: &mut Vec<Entity>) {
    for (i, dx) in [-0.8f32, 0.8].into_iter().enumerate() {
        out.push(
            world.spawn_bundle((
                Transform::from_translation(floor + Vec3::new(dx, ROOM.y - 0.1, 0.0))
                    .looking_to(Vec3::NEG_Y, Vec3::Z),
                SpotLight {
                    color: [1.0, 0.85, 0.6],
                    intensity: 900.0,
                    range: 2.8,
                    inner_angle: 0.3,
                    outer_angle: 0.6,
                    shadows: i == 0,
                    volumetric: if i == 1 { 1.0 } else { 0.0 },
                    ..Default::default()
                },
            )),
        );
    }
    out.push(world.spawn_bundle((
        Transform::from_translation(floor + Vec3::new(0.0, 1.2, 0.0)),
        PointLight {
            color: [1.0, 0.7, 0.4],
            intensity: 120.0,
            range: 1.2,
            shadows: false,
            ..Default::default()
        },
    )));
}
