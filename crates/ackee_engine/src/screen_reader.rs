//! Screen readers (Phase 59e): what a game shows as text, given to Narrator, NVDA or VoiceOver
//! through AccessKit.
//!
//! Every frame the window's tree is the screen canvas's text -- lines, text boxes and rich
//! text, in the order they were drawn, a rich text's icons read as their buttons' names -- and
//! a live region with the captions showing, which a screen reader speaks as they change. The
//! tree is only built while a screen reader is listening: the runner then keeps a
//! [`ScreenReaderTree`] resource, which the frame's end fills from the canvas before clearing
//! it.
//!
//! The widgets gameplay describes with ABI 1.49's `ui_accessible` (the widget kits describe
//! every widget they draw) follow the text, each a node of its role (button, check box,
//! slider, list item, tab, text field, combo box or label) named by its label, and the one
//! with the keyboard's focus has the tree's focus, so a screen reader announces it as the
//! player moves. A frame that describes no focused widget leaves the focus on the window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use accesskit::{Live, Node, NodeId, Role, Tree, TreeId, TreeUpdate};
use ackee_ecs::World;
use ackee_scene::rich_text;
use ackee_scene::ui::{AccessibleWidget, UiCanvas, UiCommand};
use ackee_script_host::ffi::{
    ACKEE_ROLE_BUTTON, ACKEE_ROLE_CYCLE, ACKEE_ROLE_LIST_ITEM, ACKEE_ROLE_SLIDER, ACKEE_ROLE_TAB,
    ACKEE_ROLE_TEXT_FIELD, ACKEE_ROLE_TOGGLE,
};

use crate::accessibility::Captions;

/// The window's node.
pub const WINDOW: NodeId = NodeId(0);
/// The captions' live region.
pub const CAPTIONS: NodeId = NodeId(1);
/// The first of the canvas's text nodes, one per text draw in order.
const FIRST_TEXT: u64 = 2;
/// The first of the described widgets' nodes, one per widget in order (ABI 1.49).
const FIRST_WIDGET: u64 = 1 << 32;

/// What a screen reader is given for one frame: the text it reads, in order, and the
/// captions' live region.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScreenReaderTree {
    pub texts: Vec<String>,
    /// The widgets gameplay described this frame (ABI 1.49's `ui_accessible`), in order.
    pub widgets: Vec<AccessibleWidget>,
    /// The captions showing, a line each, as drawn (`Ada: The bridge is out.`).
    pub captions: Vec<String>,
}

impl ScreenReaderTree {
    /// The world's screen canvas and captions this frame.
    pub fn of(world: &World) -> Self {
        let texts = world
            .resource::<UiCanvas>()
            .map(|canvas| canvas.commands.iter().filter_map(spoken).collect())
            .unwrap_or_default();
        let widgets = world
            .resource::<UiCanvas>()
            .map(|canvas| canvas.accessible.clone())
            .unwrap_or_default();
        let captions = world
            .resource::<Captions>()
            .map(|captions| {
                captions
                    .active
                    .iter()
                    .map(|caption| match &caption.speaker {
                        Some(speaker) => format!("{speaker}: {}", caption.text),
                        None => caption.text.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        ScreenReaderTree {
            texts,
            widgets,
            captions,
        }
    }

    /// The AccessKit update: the whole tree every time, focus on the focused widget, or on the
    /// window when none is.
    pub fn update(&self, title: &str) -> TreeUpdate {
        let mut window = Node::new(Role::Window);
        window.set_label(title);
        let mut nodes = Vec::with_capacity(self.texts.len() + 2);
        let mut children = Vec::with_capacity(self.texts.len() + 1);
        for (i, text) in self.texts.iter().enumerate() {
            let id = NodeId(FIRST_TEXT + i as u64);
            let mut node = Node::new(Role::Label);
            node.set_value(text.as_str());
            nodes.push((id, node));
            children.push(id);
        }
        let mut focus = WINDOW;
        for (i, widget) in self.widgets.iter().enumerate() {
            let id = NodeId(FIRST_WIDGET + i as u64);
            let mut node = Node::new(role(widget.role));
            node.set_label(widget.label.as_str());
            node.add_action(accesskit::Action::Focus);
            if widget.focused {
                focus = id;
            }
            nodes.push((id, node));
            children.push(id);
        }
        // Captions last: what the scene says over the UI.
        let mut captions = Node::new(Role::Label);
        captions.set_live(Live::Polite);
        captions.set_value(self.captions.join("\n"));
        nodes.push((CAPTIONS, captions));
        children.push(CAPTIONS);
        window.set_children(children);
        nodes.insert(0, (WINDOW, window));
        let mut tree = Tree::new(WINDOW);
        tree.toolkit_name = Some("Ackee".into());
        TreeUpdate {
            nodes,
            tree: Some(tree),
            tree_id: TreeId::ROOT,
            focus,
        }
    }
}

/// AccessKit's role for a widget's `ACKEE_ROLE_*`.
fn role(role: u32) -> Role {
    match role {
        ACKEE_ROLE_BUTTON => Role::Button,
        ACKEE_ROLE_TOGGLE => Role::CheckBox,
        ACKEE_ROLE_SLIDER => Role::Slider,
        ACKEE_ROLE_LIST_ITEM => Role::ListBoxOption,
        ACKEE_ROLE_TAB => Role::Tab,
        ACKEE_ROLE_TEXT_FIELD => Role::TextInput,
        ACKEE_ROLE_CYCLE => Role::ComboBox,
        _ => Role::Label,
    }
}

/// What a screen reader says for a draw: a line's or box's text, a rich text's words with
/// its images read as their labels; nothing for shapes and images.
fn spoken(command: &UiCommand) -> Option<String> {
    let text = match command {
        UiCommand::Text { text, .. }
        | UiCommand::TextBox { text, .. }
        | UiCommand::StyledText { text, .. } => text.clone(),
        UiCommand::RichText { text, .. } => rich_text::parse(text)
            .into_iter()
            .map(|span| match span.image {
                Some((_, label)) => label,
                None => span.icon.unwrap_or(span.text),
            })
            .collect(),
        _ => return None,
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

/// The frame's end: what the canvas showed, kept while a screen reader listens (the runner
/// inserts the resource then), before the canvas is cleared.
pub(crate) fn keep_frame(world: &mut World) {
    if world.resource::<ScreenReaderTree>().is_some() {
        let tree = ScreenReaderTree::of(world);
        world.insert_resource(tree);
    }
}

/// The window's AccessKit adapter: created with the window, before it is shown, as AccessKit
/// asks; fed the window's events; given a tree after each frame while a screen reader listens.
pub(crate) struct ScreenReader {
    adapter: accesskit_winit::Adapter,
    listening: Arc<AtomicBool>,
}

/// A screen reader asked for the tree: there is none until the next frame has drawn, which
/// gives it through `update_if_active`.
struct Listen(Arc<AtomicBool>);

impl accesskit::ActivationHandler for Listen {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.store(true, Ordering::Relaxed);
        None
    }
}

impl accesskit::DeactivationHandler for Listen {
    fn deactivate_accessibility(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Gameplay has no actions to take yet: focus and clicks from a screen reader wait for the
/// gameplay call that names widgets (ABI 1.49).
struct NoActions;

impl accesskit::ActionHandler for NoActions {
    fn do_action(&mut self, _request: accesskit::ActionRequest) {}
}

impl ScreenReader {
    /// Before the window is first shown.
    pub(crate) fn new(
        event_loop: &winit::event_loop::ActiveEventLoop,
        window: &winit::window::Window,
    ) -> Self {
        let listening = Arc::new(AtomicBool::new(false));
        ScreenReader {
            adapter: accesskit_winit::Adapter::with_direct_handlers(
                event_loop,
                window,
                Listen(Arc::clone(&listening)),
                NoActions,
                Listen(Arc::clone(&listening)),
            ),
            listening,
        }
    }

    pub(crate) fn window_event(
        &mut self,
        window: &winit::window::Window,
        event: &winit::event::WindowEvent,
    ) {
        self.adapter.process_event(window, event);
    }

    /// After a frame: the tree the frame kept, while a screen reader is listening; and whether
    /// the next frame keeps one.
    pub(crate) fn frame(&mut self, world: &mut World, title: &str) {
        if !self.listening.load(Ordering::Relaxed) {
            world.remove_resource::<ScreenReaderTree>();
            return;
        }
        match world.resource::<ScreenReaderTree>() {
            Some(tree) => self.adapter.update_if_active(|| tree.update(title)),
            None => {
                world.insert_resource(ScreenReaderTree::default());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::ui::TextAlign;

    #[test]
    fn text_draws_are_read_in_order_and_shapes_are_not() {
        let mut canvas = UiCanvas::default();
        canvas.rect([0.0, 0.0, 10.0, 10.0], [1.0; 4]);
        canvas.text([0.0, 0.0], 20.0, [1.0; 4], TextAlign::Left, "Score  12");
        canvas.rich_text(
            [0.0, 30.0],
            20.0,
            [1.0; 4],
            TextAlign::Left,
            0,
            0,
            "Press [img=ui/glyphs/Space.png|Space] to [b]jump[/b]",
        );
        let mut world = World::new();
        world.insert_resource(canvas);
        let tree = ScreenReaderTree::of(&world);
        assert_eq!(tree.texts, ["Score 12", "Press Space to jump"]);
        assert!(tree.captions.is_empty());
        let update = tree.update("Game");
        assert_eq!(update.focus, WINDOW);
        let (id, window) = &update.nodes[0];
        assert_eq!((*id, window.role()), (WINDOW, Role::Window));
        assert_eq!(window.label(), Some("Game"));
        assert_eq!(
            window.children(),
            [NodeId(FIRST_TEXT), NodeId(FIRST_TEXT + 1), CAPTIONS]
        );
        let captions = update.nodes.iter().find(|(id, _)| *id == CAPTIONS).unwrap();
        assert_eq!(captions.1.live(), Some(Live::Polite));
    }

    /// ABI 1.49: described widgets are nodes of their roles, and the focused one has the
    /// tree's focus.
    #[test]
    fn described_widgets_have_their_roles_and_the_focus() {
        let mut canvas = UiCanvas::default();
        let widget = |role, label: &str, focused| AccessibleWidget {
            role,
            label: label.to_owned(),
            focused,
        };
        canvas.accessible = vec![
            widget(ACKEE_ROLE_BUTTON, "Resume", false),
            widget(ACKEE_ROLE_SLIDER, "Volume", true),
            widget(ACKEE_ROLE_TOGGLE, "Invert Y", false),
        ];
        let mut world = World::new();
        world.insert_resource(canvas);
        let tree = ScreenReaderTree::of(&world);
        assert_eq!(tree.widgets.len(), 3);
        let update = tree.update("Game");
        assert_eq!(update.focus, NodeId(FIRST_WIDGET + 1));
        let node = |id| &update.nodes.iter().find(|(n, _)| *n == id).unwrap().1;
        assert_eq!(node(NodeId(FIRST_WIDGET)).role(), Role::Button);
        assert_eq!(node(NodeId(FIRST_WIDGET)).label(), Some("Resume"));
        assert_eq!(node(NodeId(FIRST_WIDGET + 1)).role(), Role::Slider);
        assert_eq!(node(NodeId(FIRST_WIDGET + 2)).role(), Role::CheckBox);
        assert_eq!(
            node(WINDOW).children(),
            [
                NodeId(FIRST_WIDGET),
                NodeId(FIRST_WIDGET + 1),
                NodeId(FIRST_WIDGET + 2),
                CAPTIONS
            ]
        );
        // With nothing focused, the window keeps the focus.
        let mut world = World::new();
        world.insert_resource(UiCanvas {
            accessible: vec![widget(ACKEE_ROLE_BUTTON, "Quit", false)],
            ..UiCanvas::default()
        });
        assert_eq!(ScreenReaderTree::of(&world).update("Game").focus, WINDOW);
    }
}
