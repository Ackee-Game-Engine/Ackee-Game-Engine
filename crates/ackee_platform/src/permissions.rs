//! Runtime permissions (Phase 100A19): the microphone (voice chat, Phase 95's recording), the
//! camera and notifications, asked for through one API on every platform.
//!
//! Each permission's reason comes from `ackee.toml`'s `[permissions]` and is written where the
//! platform shows it: Info.plist on iOS and macOS ([`info_plist_keys`]), the manifest on
//! Android (Phase 100B10). iOS ends an app that asks for a permission it gave no reason for,
//! so [`Permissions::request`] refuses one without a reason before the platform sees it.
//!
//! The platform asks the player once. After a refusal a request is answered `Denied` from what
//! is known, without asking again, so a game that asks every frame cannot put the system's
//! prompt up in a loop; the player changes their mind in the system's settings.

use std::collections::BTreeMap;

/// A permission a game can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    Microphone,
    Camera,
    Notifications,
}

impl Permission {
    pub const ALL: [Self; 3] = [Self::Microphone, Self::Camera, Self::Notifications];

    /// The name `ackee.toml` and gameplay use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Microphone => "microphone",
            Self::Camera => "camera",
            Self::Notifications => "notifications",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The Info.plist key iOS and macOS read the reason from; notifications have none.
    pub fn info_plist_key(self) -> Option<&'static str> {
        match self {
            Self::Microphone => Some("NSMicrophoneUsageDescription"),
            Self::Camera => Some("NSCameraUsageDescription"),
            Self::Notifications => None,
        }
    }
}

/// Where a permission stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionState {
    /// Not asked yet.
    NotAsked,
    /// The prompt is up; the answer comes later.
    Asking,
    Granted,
    /// The player said no, here or in the system's settings.
    Denied,
    /// Not the player's to give (parental controls, a managed device).
    Restricted,
    /// The device has no such thing, or the game gave no reason for it.
    Unavailable,
}

/// The platform's side: what it knows, and putting up its prompt.
pub trait PermissionBackend: std::fmt::Debug + Send + Sync {
    fn state(&self, permission: Permission) -> PermissionState;
    /// Puts up the system's prompt; the answer arrives through [`Permissions::answer`].
    fn prompt(&mut self, permission: Permission);
}

/// A platform that never prompts: desktop, where a microphone needs no permission.
#[derive(Debug, Default)]
pub struct DesktopPermissions;

impl PermissionBackend for DesktopPermissions {
    fn state(&self, _permission: Permission) -> PermissionState {
        PermissionState::Granted
    }

    fn prompt(&mut self, _permission: Permission) {}
}

/// The permissions resource gameplay asks through.
#[derive(Debug)]
pub struct Permissions {
    backend: Box<dyn PermissionBackend>,
    /// `[permissions]`: the reason for each permission the game asks for.
    reasons: BTreeMap<Permission, String>,
    known: BTreeMap<Permission, PermissionState>,
    /// Answers that came in, for the game to read once.
    answered: Vec<(Permission, PermissionState)>,
}

impl Permissions {
    pub fn new(backend: Box<dyn PermissionBackend>, reasons: BTreeMap<Permission, String>) -> Self {
        Self {
            backend,
            reasons,
            known: BTreeMap::new(),
            answered: Vec::new(),
        }
    }

    /// Where `permission` stands now.
    pub fn state(&self, permission: Permission) -> PermissionState {
        if self.needs_reason(permission) {
            return PermissionState::Unavailable;
        }
        match self.known.get(&permission) {
            Some(state) => *state,
            None => self.backend.state(permission),
        }
    }

    fn needs_reason(&self, permission: Permission) -> bool {
        permission.info_plist_key().is_some()
            && self
                .reasons
                .get(&permission)
                .is_none_or(|reason| reason.trim().is_empty())
    }

    /// Asks for `permission`: puts up the system's prompt only if the player has never been
    /// asked. Returns where it stands after the call.
    pub fn request(&mut self, permission: Permission) -> PermissionState {
        let state = self.state(permission);
        if state == PermissionState::NotAsked {
            self.known.insert(permission, PermissionState::Asking);
            self.backend.prompt(permission);
            return PermissionState::Asking;
        }
        state
    }

    /// The platform's answer to a prompt.
    pub fn answer(&mut self, permission: Permission, state: PermissionState) {
        self.known.insert(permission, state);
        self.answered.push((permission, state));
    }

    /// The answers that came in since the last call, each once.
    pub fn take_answers(&mut self) -> Vec<(Permission, PermissionState)> {
        std::mem::take(&mut self.answered)
    }
}

/// The Info.plist entries for a game's `[permissions]`: each key with its reason, in order.
pub fn info_plist_keys(reasons: &BTreeMap<Permission, String>) -> Vec<(&'static str, String)> {
    reasons
        .iter()
        .filter_map(|(permission, reason)| Some((permission.info_plist_key()?, reason.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A phone whose prompt the test answers, counting the prompts.
    #[derive(Debug, Default, Clone)]
    struct Phone {
        prompts: Arc<Mutex<Vec<Permission>>>,
    }

    impl PermissionBackend for Phone {
        fn state(&self, _permission: Permission) -> PermissionState {
            PermissionState::NotAsked
        }

        fn prompt(&mut self, permission: Permission) {
            self.prompts.lock().unwrap().push(permission);
        }
    }

    fn reasons() -> BTreeMap<Permission, String> {
        BTreeMap::from([(Permission::Microphone, "Voice chat with your team".into())])
    }

    #[test]
    fn a_refused_permission_is_reported_once_and_never_asked_again() {
        let phone = Phone::default();
        let mut permissions = Permissions::new(Box::new(phone.clone()), reasons());
        assert_eq!(
            permissions.request(Permission::Microphone),
            PermissionState::Asking
        );
        // Asking every frame while the prompt is up does not put up another.
        for _ in 0..100 {
            assert_eq!(
                permissions.request(Permission::Microphone),
                PermissionState::Asking
            );
        }
        permissions.answer(Permission::Microphone, PermissionState::Denied);
        assert_eq!(
            permissions.take_answers(),
            [(Permission::Microphone, PermissionState::Denied)]
        );
        assert!(permissions.take_answers().is_empty(), "reported once");
        for _ in 0..100 {
            assert_eq!(
                permissions.request(Permission::Microphone),
                PermissionState::Denied
            );
        }
        assert_eq!(*phone.prompts.lock().unwrap(), [Permission::Microphone]);
    }

    #[test]
    fn a_permission_without_a_reason_is_refused_before_the_platform_sees_it() {
        let phone = Phone::default();
        let mut permissions = Permissions::new(Box::new(phone.clone()), reasons());
        assert_eq!(
            permissions.request(Permission::Camera),
            PermissionState::Unavailable
        );
        assert!(phone.prompts.lock().unwrap().is_empty());
        // Notifications have no reason text on Apple's platforms.
        assert_eq!(
            permissions.request(Permission::Notifications),
            PermissionState::Asking
        );
    }

    #[test]
    fn the_desktop_grants_without_a_prompt_and_reasons_go_into_the_plist() {
        let mut permissions = Permissions::new(Box::new(DesktopPermissions), reasons());
        assert_eq!(
            permissions.request(Permission::Microphone),
            PermissionState::Granted
        );
        let mut all = reasons();
        all.insert(Permission::Camera, "Scan a code".into());
        all.insert(Permission::Notifications, "unused".into());
        assert_eq!(
            info_plist_keys(&all),
            [
                (
                    "NSMicrophoneUsageDescription",
                    "Voice chat with your team".to_owned()
                ),
                ("NSCameraUsageDescription", "Scan a code".to_owned()),
            ]
        );
        assert_eq!(Permission::parse("camera"), Some(Permission::Camera));
    }
}
