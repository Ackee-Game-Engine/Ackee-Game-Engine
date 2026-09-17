//! Prints the game schedule: every stage, the layers it runs in, and what each system declared.
//!
//! The book's "Threads" chapter embeds this output, so the table there cannot drift from the
//! schedule it describes.
//!
//! ```text
//! cargo run -p ackee_engine --example describe_schedule
//! ```

use ackee_ecs::World;
use ackee_engine::game::add_game_systems;
use ackee_engine::schedule::Schedule;

fn main() {
    let mut schedule = Schedule::new();
    add_game_systems(&mut schedule, false);
    print!("{}", schedule.describe(&mut World::new()));
}
