//! The engine's own consent prompt (Phase 29e, ADR 0074).
//!
//! A game that names a crash service (`[crash] dsn`) or a telemetry endpoint
//! (`[telemetry] endpoint`) has to ask the player before anything is sent. Most games ask in
//! their own screens through the consent calls (ABI 1.21) and set `[privacy] prompt = "game"`;
//! for the rest, this asks on first launch: one question at a time, crash reports first, drawn
//! over the game in the UI layer and answered with the mouse, the keyboard (arrows and Enter, or
//! Y and N) or a pad (left and right, A and B). An answer is kept in the player's settings like
//! any other, so it is asked once. Only the windowed player inserts [`PrivacyPrompt`]; nothing
//! is drawn anywhere else.

use ackee_ecs::World;
use ackee_platform::{Input, KeyCode, MouseButton, PadButton};
use ackee_scene::PlayerSettings;
use ackee_scene::ui::{TextAlign, UI_HEIGHT, UiCanvas};

/// Asks for consent on first launch. Present only where the engine is to ask.
#[derive(Debug, Clone, Default)]
pub struct PrivacyPrompt {
    /// The button with keyboard and pad focus: 0 yes, 1 no.
    focus: usize,
}

/// What is being asked now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    CrashReports,
    Telemetry,
}

impl Question {
    fn setting(self) -> &'static str {
        match self {
            Self::CrashReports => ackee_report::CRASH_CONSENT_SETTING,
            Self::Telemetry => ackee_report::TELEMETRY_CONSENT_SETTING,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::CrashReports => "Send crash reports?",
            Self::Telemetry => "Share anonymous statistics?",
        }
    }

    /// The explanation, a line at a time (the UI font draws no wrapped text).
    fn body(self) -> [&'static str; 3] {
        match self {
            Self::CrashReports => [
                "If the game crashes, a report of what happened -- the error, your",
                "system and graphics card, and the game's log -- can be sent to its",
                "developers when you next start it. Nothing personal is included.",
            ],
            Self::Telemetry => [
                "How the game runs on your machine: your hardware, load times and",
                "frame rates, with a random id. Nothing personal is included, and",
                "nothing you do in the game.",
            ],
        }
    }
}

/// The next unanswered question, if the game has somewhere to send its answer.
fn question(settings: &PlayerSettings) -> Option<Question> {
    let unanswered = |q: Question| !settings.values.contains_key(q.setting());
    if ackee_report::sending_configured() && unanswered(Question::CrashReports) {
        Some(Question::CrashReports)
    } else if ackee_report::telemetry_configured() && unanswered(Question::Telemetry) {
        Some(Question::Telemetry)
    } else {
        None
    }
}

const PANEL: [f32; 2] = [820.0, 300.0];
const BUTTON: [f32; 2] = [220.0, 56.0];
const LABELS: [&str; 2] = ["Yes, share", "No thanks"];

/// The two buttons' rectangles, in UI units, on a canvas `width` wide.
fn buttons(width: f32) -> [[f32; 4]; 2] {
    let centre = width / 2.0;
    let y = UI_HEIGHT / 2.0 + PANEL[1] / 2.0 - BUTTON[1] - 28.0;
    [
        [centre - BUTTON[0] - 20.0, y, BUTTON[0], BUTTON[1]],
        [centre + 20.0, y, BUTTON[0], BUTTON[1]],
    ]
}

fn inside(rect: [f32; 4], point: [f32; 2]) -> bool {
    point[0] >= rect[0]
        && point[0] <= rect[0] + rect[2]
        && point[1] >= rect[1]
        && point[1] <= rect[1] + rect[3]
}

/// Draws the prompt and takes the player's answer. Runs every frame; does nothing without a
/// [`PrivacyPrompt`] or once nothing is left to ask.
pub fn privacy_prompt_system(world: &mut World) {
    let Some(mut prompt) = world.resource::<PrivacyPrompt>().cloned() else {
        return;
    };
    let Some(asking) = world.resource::<PlayerSettings>().and_then(question) else {
        return;
    };
    let width = world
        .resource::<UiCanvas>()
        .map_or(UI_HEIGHT * 16.0 / 9.0, |canvas| canvas.size[0]);
    let rects = buttons(width);

    // The answer, from whichever of the mouse, the keyboard or a pad gave one.
    let mut answer = None;
    if let Some(input) = world.resource::<Input>() {
        let cursor = input
            .cursor_position()
            .zip(input.window_size())
            .map(|(cursor, window)| {
                let scale = UI_HEIGHT / window.y.max(1.0);
                [cursor.x * scale, cursor.y * scale]
            });
        if input.mouse_pressed(MouseButton::Left)
            && let Some(cursor) = cursor
            && let Some(clicked) = rects.iter().position(|&rect| inside(rect, cursor))
        {
            answer = Some(clicked == 0);
        }
        if input.key_pressed(KeyCode::ArrowLeft) || input.pad_pressed(PadButton::DPadLeft) {
            prompt.focus = 0;
        }
        if input.key_pressed(KeyCode::ArrowRight) || input.pad_pressed(PadButton::DPadRight) {
            prompt.focus = 1;
        }
        if input.key_pressed(KeyCode::Tab) {
            prompt.focus = 1 - prompt.focus;
        }
        if input.key_pressed(KeyCode::Enter)
            || input.key_pressed(KeyCode::Space)
            || input.pad_pressed(PadButton::South)
        {
            answer = Some(prompt.focus == 0);
        }
        if input.key_pressed(KeyCode::KeyY) {
            answer = Some(true);
        }
        if input.key_pressed(KeyCode::KeyN) || input.pad_pressed(PadButton::East) {
            answer = Some(false);
        }
    }

    if let Some(granted) = answer {
        if let Some(settings) = world.resource_mut::<PlayerSettings>() {
            settings
                .values
                .insert(asking.setting().to_owned(), if granted { 1.0 } else { 0.0 });
            settings.dirty = true;
        }
        prompt.focus = 0;
        world.insert_resource(prompt);
        return;
    }
    world.insert_resource(prompt.clone());

    let Some(canvas) = world.resource_mut::<UiCanvas>() else {
        return;
    };
    let centre = width / 2.0;
    let top = UI_HEIGHT / 2.0 - PANEL[1] / 2.0;
    canvas.rect([0.0, 0.0, width, UI_HEIGHT], [0.0, 0.0, 0.0, 0.7]);
    canvas.rect(
        [centre - PANEL[0] / 2.0, top, PANEL[0], PANEL[1]],
        [0.09, 0.09, 0.11, 0.97],
    );
    let white = [1.0, 1.0, 1.0, 1.0];
    canvas.text(
        [centre, top + 28.0],
        30.0,
        white,
        TextAlign::Center,
        asking.title(),
    );
    for (line, text) in asking.body().into_iter().enumerate() {
        canvas.text(
            [centre, top + 86.0 + line as f32 * 26.0],
            18.0,
            [0.85, 0.85, 0.88, 1.0],
            TextAlign::Center,
            text,
        );
    }
    canvas.text(
        [centre, top + 172.0],
        15.0,
        [0.6, 0.6, 0.65, 1.0],
        TextAlign::Center,
        "You can change this later in the options.",
    );
    for (index, rect) in rects.into_iter().enumerate() {
        let focused = index == prompt.focus;
        let fill = if focused {
            [0.27, 0.52, 0.86, 1.0]
        } else {
            [0.2, 0.2, 0.24, 1.0]
        };
        canvas.rect(rect, fill);
        canvas.text(
            [rect[0] + rect[2] / 2.0, rect[1] + 16.0],
            20.0,
            white,
            TextAlign::Center,
            LABELS[index],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_sit_side_by_side_inside_the_panel() {
        let [yes, no] = buttons(1280.0);
        assert!(yes[0] + yes[2] < no[0], "yes is left of no");
        assert!(inside(yes, [yes[0] + 1.0, yes[1] + 1.0]));
        assert!(!inside(no, [yes[0] + 1.0, yes[1] + 1.0]));
        let panel_bottom = UI_HEIGHT / 2.0 + PANEL[1] / 2.0;
        assert!(yes[1] + yes[3] < panel_bottom);
    }

    #[test]
    fn nothing_is_asked_without_somewhere_to_send() {
        // This test process configures neither crash reports nor telemetry.
        assert_eq!(question(&PlayerSettings::default()), None);
    }
}
