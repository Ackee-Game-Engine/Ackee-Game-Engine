//! How a window's frames reach the display: the V-Sync mode a game asks for, and the present
//! mode of the surface that carries it out ([ADR 0058](../../../docs/adr/0058-frame-pacing.md)).
//!
//! A game asks for one of four behaviours rather than a present mode, because which present
//! modes a surface offers depends on the GPU, the driver and the backend, and a menu cannot
//! offer what it cannot see. Each behaviour is a list of present modes in order of preference;
//! the first one the surface supports is used, and FIFO, which every surface supports, is the
//! last resort of all of them.
//!
//! | `vsync_mode` | Behaviour | Present modes, preferred first |
//! |---|---|---|
//! | 0 `Off` | No waiting for the display and no tearing | Mailbox, Immediate, FIFO |
//! | 1 `On` | Every frame waits for a refresh | FIFO |
//! | 2 `Adaptive` | Waits for a refresh, tears a frame that misses one | FIFO relaxed, FIFO |
//! | 3 `Tearing` | No waiting, torn frames allowed: the least latency | Immediate, Mailbox, FIFO |
//!
//! `Off` prefers Mailbox over Immediate: the frame shown at each refresh is the newest whole
//! one, so the game runs as fast as it likes and nothing tears, at a latency within a refresh of
//! Immediate's. Where the surface has no Mailbox (some drivers, and D3D12 without
//! `DXGI_FEATURE_PRESENT_ALLOW_TEARING` offers only FIFO and Mailbox), Immediate stands in. That
//! is the V-Sync switch most games show; `Tearing` is there for a player who wants the last
//! fraction of a refresh and does not mind the tear.

/// Frames a second a frame rate limit may ask for (`frame_rate_limit` by name); 0, no limit,
/// is the one value outside it that is taken.
pub const FRAME_RATE_LIMIT_RANGE: (f32, f32) = (1.0, 1000.0);

/// The present modes by the names `present_mode_available_<name>` asks after.
pub const PRESENT_MODE_NAMES: [(&str, wgpu::PresentMode); 4] = [
    ("fifo", wgpu::PresentMode::Fifo),
    ("fifo_relaxed", wgpu::PresentMode::FifoRelaxed),
    ("mailbox", wgpu::PresentMode::Mailbox),
    ("immediate", wgpu::PresentMode::Immediate),
];

/// The present mode [`PRESENT_MODE_NAMES`] calls `name`.
pub fn present_mode_named(name: &str) -> Option<wgpu::PresentMode> {
    PRESENT_MODE_NAMES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, mode)| *mode)
}

/// What a game asks of presentation: `vsync_mode` by name, and `vsync` as a switch between
/// [`VsyncMode::On`] and [`VsyncMode::Off`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VsyncMode {
    /// No waiting for the display, no tearing where the surface can avoid it (Mailbox).
    Off,
    /// Every frame waits for a refresh (FIFO). The default.
    #[default]
    On,
    /// Waits for a refresh, and shows a late frame at once, torn (FIFO relaxed).
    Adaptive,
    /// No waiting and tearing allowed (Immediate): the least latency.
    Tearing,
}

impl VsyncMode {
    /// Every mode, in the order `vsync_mode` numbers them.
    pub const ALL: [Self; 4] = [Self::Off, Self::On, Self::Adaptive, Self::Tearing];

    /// The mode `vsync_mode` numbers `index`, if it is one.
    pub fn from_index(index: f32) -> Option<Self> {
        (index.fract() == 0.0 && (0.0..4.0).contains(&index)).then(|| Self::ALL[index as usize])
    }

    /// The number `vsync_mode` reads for this mode.
    pub fn index(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::On => 1,
            Self::Adaptive => 2,
            Self::Tearing => 3,
        }
    }

    /// What `vsync` reads: whether presentation waits for the display.
    pub fn waits(self) -> bool {
        matches!(self, Self::On | Self::Adaptive)
    }

    /// The present modes that carry this mode out, preferred first. FIFO is always last, since
    /// every surface has it.
    pub fn preferences(self) -> &'static [wgpu::PresentMode] {
        use wgpu::PresentMode::{Fifo, FifoRelaxed, Immediate, Mailbox};
        match self {
            Self::Off => &[Mailbox, Immediate, Fifo],
            Self::On => &[Fifo],
            Self::Adaptive => &[FifoRelaxed, Fifo],
            Self::Tearing => &[Immediate, Mailbox, Fifo],
        }
    }

    /// The present mode this mode takes on a surface that supports `supported`: the first of
    /// [`VsyncMode::preferences`] among them, or FIFO where the list says nothing useful.
    pub fn choose(self, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
        self.preferences()
            .iter()
            .copied()
            .find(|mode| supported.contains(mode))
            .unwrap_or(wgpu::PresentMode::Fifo)
    }
}

/// Whether a present mode shows each frame at a refresh of the display, so the display is what
/// paces the frames: FIFO, and FIFO relaxed while the game keeps up.
pub fn waits_for_display(mode: wgpu::PresentMode) -> bool {
    matches!(
        mode,
        wgpu::PresentMode::Fifo | wgpu::PresentMode::FifoRelaxed | wgpu::PresentMode::AutoVsync
    )
}

/// The number `present_mode` reads for a present mode: 1 FIFO, 2 FIFO relaxed, 3 Mailbox,
/// 4 Immediate. 0 is kept for "no surface".
pub fn present_mode_index(mode: wgpu::PresentMode) -> u32 {
    match mode {
        wgpu::PresentMode::Fifo | wgpu::PresentMode::AutoVsync => 1,
        wgpu::PresentMode::FifoRelaxed => 2,
        wgpu::PresentMode::Mailbox => 3,
        wgpu::PresentMode::Immediate | wgpu::PresentMode::AutoNoVsync => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::PresentMode::{Fifo, FifoRelaxed, Immediate, Mailbox};

    #[test]
    fn modes_are_numbered_as_the_names_say() {
        for mode in VsyncMode::ALL {
            assert_eq!(VsyncMode::from_index(mode.index() as f32), Some(mode));
        }
        assert_eq!(VsyncMode::from_index(1.5), None);
        assert_eq!(VsyncMode::from_index(4.0), None);
        assert_eq!(VsyncMode::from_index(-1.0), None);
        assert_eq!(VsyncMode::from_index(f32::NAN), None);
        assert_eq!(VsyncMode::default(), VsyncMode::On);
        assert!(VsyncMode::On.waits() && VsyncMode::Adaptive.waits());
        assert!(!VsyncMode::Off.waits() && !VsyncMode::Tearing.waits());
    }

    #[test]
    fn each_mode_takes_the_first_present_mode_the_surface_has() {
        let everything = [Fifo, FifoRelaxed, Mailbox, Immediate];
        assert_eq!(VsyncMode::Off.choose(&everything), Mailbox);
        assert_eq!(VsyncMode::On.choose(&everything), Fifo);
        assert_eq!(VsyncMode::Adaptive.choose(&everything), FifoRelaxed);
        assert_eq!(VsyncMode::Tearing.choose(&everything), Immediate);
        // D3D12 without the tearing feature: FIFO and Mailbox.
        assert_eq!(VsyncMode::Off.choose(&[Fifo, Mailbox]), Mailbox);
        assert_eq!(VsyncMode::Tearing.choose(&[Fifo, Mailbox]), Mailbox);
        assert_eq!(VsyncMode::Adaptive.choose(&[Fifo, Mailbox]), Fifo);
        // A driver without Mailbox: Off tears rather than wait.
        assert_eq!(VsyncMode::Off.choose(&[Fifo, Immediate]), Immediate);
        // FIFO alone, or a surface that says nothing: FIFO whatever is asked.
        for mode in VsyncMode::ALL {
            assert_eq!(mode.choose(&[Fifo]), Fifo);
            assert_eq!(mode.choose(&[]), Fifo);
        }
    }

    #[test]
    fn only_the_fifo_modes_wait_for_the_display() {
        assert!(waits_for_display(Fifo) && waits_for_display(FifoRelaxed));
        assert!(!waits_for_display(Mailbox) && !waits_for_display(Immediate));
        assert_eq!(
            [Fifo, FifoRelaxed, Mailbox, Immediate].map(present_mode_index),
            [1, 2, 3, 4]
        );
    }
}
