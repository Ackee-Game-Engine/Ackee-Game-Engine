//! The launcher's pages. Each is a method on [`crate::app::LauncherApp`] that draws into the
//! window's main area: the pages share the model, the pictures, the folder picker and the
//! dialogs, so they are parts of one thing.

mod engines;
mod learn;
mod new_project;
mod projects;
mod samples;
