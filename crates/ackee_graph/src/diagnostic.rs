//! Errors and warnings about a graph asset, pointing at the graph, node and pin they concern.

use std::fmt;

use crate::asset::NodeId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// The asset still loads and compiles.
    Warning,
    /// The asset (or the part named) can't be used until it's fixed.
    Error,
}

/// The part of an asset a diagnostic is about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Section {
    /// The asset as a whole (its version or kind).
    Asset,
    /// The variable with this name.
    Variable(String),
    /// The event graph with this name.
    EventGraph(String),
    /// The function with this name.
    Function(String),
    /// The macro with this name.
    Macro(String),
    /// The state machine with this name (animation graphs).
    StateMachine(String),
}

/// Where in an asset: a section, and optionally a node and one of its pins.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Location {
    pub section: Section,
    pub node: Option<NodeId>,
    pub pin: Option<String>,
}

impl Location {
    pub const fn asset() -> Self {
        Self {
            section: Section::Asset,
            node: None,
            pin: None,
        }
    }

    pub const fn section(section: Section) -> Self {
        Self {
            section,
            node: None,
            pin: None,
        }
    }

    #[must_use]
    pub fn node(mut self, node: NodeId) -> Self {
        self.node = Some(node);
        self
    }

    #[must_use]
    pub fn pin(mut self, pin: impl Into<String>) -> Self {
        self.pin = Some(pin.into());
        self
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.section {
            Section::Asset => f.write_str("asset")?,
            Section::Variable(name) => write!(f, "variable `{name}`")?,
            Section::EventGraph(name) => write!(f, "event graph `{name}`")?,
            Section::Function(name) => write!(f, "function `{name}`")?,
            Section::Macro(name) => write!(f, "macro `{name}`")?,
            Section::StateMachine(name) => write!(f, "state machine `{name}`")?,
        }
        if let Some(node) = self.node {
            write!(f, ", node {node}")?;
        }
        if let Some(pin) = &self.pin {
            write!(f, ", pin `{pin}`")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub location: Location,
    pub message: String,
}

impl Diagnostic {
    pub fn error(location: Location, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            location,
            message: message.into(),
        }
    }

    pub fn warning(location: Location, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            location,
            message: message.into(),
        }
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let severity = match self.severity {
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        write!(f, "{severity}: {}: {}", self.location, self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_name_their_location() {
        let d = Diagnostic::error(
            Location::section(Section::Function("Open".into()))
                .node(NodeId(12))
                .pin("speed"),
            "expected f32, got bool",
        );
        assert!(d.is_error());
        assert_eq!(
            d.to_string(),
            "error: function `Open`, node 12, pin `speed`: expected f32, got bool"
        );
        assert_eq!(
            Diagnostic::warning(Location::asset(), "old").to_string(),
            "warning: asset: old"
        );
    }
}
