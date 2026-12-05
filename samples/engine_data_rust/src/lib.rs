//! The engine data sample (ABI 1.57) in Rust: systems that query the engine's own components.
//!
//! `Velocity`, `PointLight`, `SpotLight`, `DirectionalLight` and `Camera` are query terms like a
//! module's own data (ADR 0157). The engine copies each out of its source and writes a system's
//! changes back in, so:
//!
//! - `push` holds every rigid body rolling along x at [`SPEED`] by writing its velocity;
//! - `dim` eases every point light towards half its starting brightness;
//! - `report` logs, once, the engine components a query can name and the lamp's brightness.

use ackee::prelude::*;

/// Metres per second along x.
pub const SPEED: f32 = 2.0;

/// Each light's starting brightness, kept so `dim` knows where half is.
#[derive(Data, Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Lamp {
    pub start: f32,
}

/// Frames since the start, for `report`.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Frames {
    pub count: u32,
}

/// The brightness one step of `dim` leads to: an eighth of the way to half of `start`.
pub fn dimmed(intensity: f32, start: f32) -> f32 {
    intensity + (start * 0.5 - intensity) * 0.125
}

#[system(stage = update, parallel)]
fn push(mut bodies: Query<&mut Velocity>) {
    for velocity in bodies.iter() {
        velocity.linear.x = SPEED;
    }
}

/// Remembers a light's starting brightness the first time it is seen.
#[system(stage = update)]
fn meet(mut commands: Commands, mut lights: Query<(Entity, &PointLight), Without<Lamp>>) {
    for (entity, light) in lights.iter() {
        commands.insert(
            entity,
            Lamp {
                start: light.intensity,
            },
        );
    }
}

#[system(stage = update, parallel)]
fn dim(mut lights: Query<(&mut PointLight, &Lamp)>) {
    for (light, lamp) in lights.iter() {
        light.intensity = dimmed(light.intensity, lamp.start);
    }
}

#[system(stage = post_update, main_thread)]
fn report(ctx: &SystemCtx, mut frames: ResMut<Frames>, mut lights: Query<&PointLight>) {
    frames.count += 1;
    if frames.count != 60 {
        return;
    }
    let engine = ctx.engine();
    let names = engine.engine_components();
    engine.log(
        LogLevel::Info,
        format!("engine components: {}", names.join(", ")),
    );
    if let Some(schema) = engine.component_schema("Velocity") {
        let fields: Vec<String> = schema.fields.iter().map(|f| f.name.clone()).collect();
        engine.log(
            LogLevel::Info,
            format!(
                "Velocity: {} bytes, fields {}",
                schema.size,
                fields.join(", ")
            ),
        );
    }
    for light in lights.iter() {
        engine.log(LogLevel::Info, format!("lamp at {:.0} lm", light.intensity));
    }
}

ackee::module!(
    "engine_data_rust",
    [],
    data: [Lamp],
    resources: [Frames],
    systems: [push, meet, dim, report],
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lamp_dims_to_half_and_stays() {
        let mut intensity = 1600.0;
        for _ in 0..200 {
            intensity = dimmed(intensity, 1600.0);
        }
        assert!((intensity - 800.0).abs() < 0.01, "{intensity}");
    }
}
