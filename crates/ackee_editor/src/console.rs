//! The console: engine log messages and build output, filtered by severity and by text, with
//! runs of the same line folded into one; and a command line that runs console lines (Phase
//! 85c): console variables shown and set, `stat`, `trace.*` and the rest, their output in the
//! log.

use egui::RichText;

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme::{self, Severity};
use crate::widgets;

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let lines = state.log.lines();
    let mut counts = [0usize; 4];
    for line in &lines {
        counts[Severity::of(line).index()] += 1;
    }

    ui.horizontal(|ui| {
        for severity in Severity::ALL {
            level_toggle(
                ui,
                &mut state.console_levels[severity.index()],
                severity,
                counts[severity.index()],
            );
        }
        ui.add_space(6.0);
        let collapse = state.console_collapse;
        if widgets::button(
            ui,
            None,
            "Collapse",
            if collapse {
                widgets::ButtonKind::On
            } else {
                widgets::ButtonKind::Quiet
            },
        )
        .on_hover_text("Fold a run of the same line into one, with a count")
        .clicked()
        {
            state.console_collapse = !collapse;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button(ui, Icon::Trash, "Clear the console").clicked() {
                state.log.clear();
            }
            widgets::filter_field(ui, &mut state.console_filter, "Filter", 200.0);
        });
    });
    command_line(ui, state);
    ui.add_space(2.0);

    let filter = state.console_filter.to_lowercase();
    let shown: Vec<(&String, Severity)> = lines
        .iter()
        .map(|line| (line, Severity::of(line)))
        .filter(|(line, severity)| {
            state.console_levels[severity.index()]
                && (filter.is_empty() || line.to_lowercase().contains(&filter))
        })
        .collect();
    if shown.is_empty() {
        if lines.is_empty() {
            widgets::empty_state(
                ui,
                Icon::Terminal,
                "Nothing logged yet",
                "Engine messages, gameplay logs and build output arrive here.",
            );
        } else {
            widgets::empty_state(
                ui,
                Icon::Search,
                "Every line is filtered out",
                "Turn a severity back on, or clear the filter.",
            );
        }
        return;
    }

    // A run of identical lines is one row and a count.
    let mut rows: Vec<(&String, Severity, usize)> = Vec::new();
    for (line, severity) in shown {
        match rows.last_mut() {
            Some((last, _, count)) if state.console_collapse && *last == line => *count += 1,
            _ => rows.push((line, severity, 1)),
        }
    }

    egui::ScrollArea::both()
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (index, (line, severity, count)) in rows.iter().enumerate() {
                ui.horizontal(|ui| {
                    // Every other row is a shade apart, so long lines stay on their own row.
                    if index % 2 == 1 {
                        let band = egui::Rect::from_min_size(
                            egui::pos2(ui.max_rect().left(), ui.cursor().top()),
                            egui::vec2(ui.max_rect().width().max(ui.clip_rect().width()), 17.0),
                        );
                        ui.painter().rect_filled(band, 0.0, theme::HEADER);
                    }
                    ui.label(
                        RichText::new(line.as_str())
                            .monospace()
                            .size(11.5)
                            .color(theme::severity_color(*severity)),
                    );
                    if *count > 1 {
                        widgets::badge(ui, &format!("\u{d7}{count}"), theme::TEXT_SECONDARY);
                    }
                });
            }
        });
}

/// A severity's switch: its name and how many lines it has, lit while those lines show.
fn level_toggle(ui: &mut egui::Ui, on: &mut bool, severity: Severity, count: usize) {
    let color = if count == 0 {
        theme::TEXT_DISABLED
    } else {
        theme::severity_color(severity)
    };
    let label = format!("{} {count}", severity.label());
    let galley = ui.painter().layout_no_wrap(
        label,
        egui::FontId::proportional(12.0),
        egui::Color32::PLACEHOLDER,
    );
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 26.0, theme::CONTROL),
        egui::Sense::click(),
    );
    if response.clicked() {
        *on = !*on;
    }
    let radius = egui::CornerRadius::same(theme::RADIUS);
    if *on {
        ui.painter().rect_filled(rect, radius, theme::RAISED);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, theme::HOVER);
    }
    ui.painter().circle_filled(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        3.0,
        if *on { color } else { theme::TEXT_DISABLED },
    );
    ui.painter().galley(
        egui::pos2(rect.left() + 18.0, rect.center().y - galley.size().y * 0.5),
        galley,
        if *on {
            theme::TEXT
        } else {
            theme::TEXT_TERTIARY
        },
    );
    response.on_hover_text(if *on {
        "Showing these lines; click to hide them"
    } else {
        "Hiding these lines; click to show them"
    });
}

thread_local! {
    /// The editor's console and the line being typed (Phase 85c).
    static COMMAND: std::cell::RefCell<(ackee_engine::core::console::Console, String)> =
        std::cell::RefCell::new((editor_console(), String::new()));
}

fn editor_console() -> ackee_engine::core::console::Console {
    let mut console = ackee_engine::core::console::Console::new();
    for command in ackee_engine::dev_console::engine_commands() {
        let _ = console.register(command);
    }
    console
}

/// A line to type console commands into; Enter runs it and puts what it printed in the log.
fn command_line(ui: &mut egui::Ui, state: &mut UiState) {
    COMMAND.with(|command| {
        let (console, input) = &mut *command.borrow_mut();
        ui.horizontal(|ui| {
            ui.label(RichText::new("]").monospace());
            let response = ui.add(
                egui::TextEdit::singleline(input)
                    .hint_text("A console variable, or a command: help, find, stat, trace.save")
                    .desired_width(ui.available_width())
                    .font(egui::TextStyle::Monospace),
            );
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let line = std::mem::take(input);
                state.log.push(format!("> {line}"));
                for out in console.run(&line) {
                    state.log.push(out);
                }
                response.request_focus();
            }
        });
    });
}
