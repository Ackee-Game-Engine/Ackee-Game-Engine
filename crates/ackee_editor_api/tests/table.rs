//! The editor's table grows at its end (Phase 84c, ADR 0085): the first version's entries keep
//! their places, so an extension built against the first version's smaller table keeps working
//! in a newer editor, and the version stays 1 while the size grows.

use std::mem::offset_of;

use ackee_editor_api::*;

#[test]
fn the_first_versions_entries_keep_their_places_and_the_table_grows_at_its_end() {
    let pointer = size_of::<usize>();
    let first = [
        offset_of!(AckeeEditorApi, label),
        offset_of!(AckeeEditorApi, button),
        offset_of!(AckeeEditorApi, checkbox),
        offset_of!(AckeeEditorApi, slider),
        offset_of!(AckeeEditorApi, separator),
        offset_of!(AckeeEditorApi, selected),
        offset_of!(AckeeEditorApi, entity_name),
        offset_of!(AckeeEditorApi, get_property),
        offset_of!(AckeeEditorApi, set_property),
        offset_of!(AckeeEditorApi, position),
        offset_of!(AckeeEditorApi, gizmo_line),
        offset_of!(AckeeEditorApi, log),
    ];
    for (i, offset) in first.iter().enumerate() {
        assert_eq!(
            *offset,
            8 + i * pointer,
            "entry {i} of the first version moved"
        );
    }
    assert_eq!(
        ACKEE_EDITOR_API_FIRST_SIZE as usize,
        8 + first.len() * pointer
    );
    assert_eq!(
        offset_of!(AckeeEditorApi, run_action),
        ACKEE_EDITOR_API_FIRST_SIZE as usize
    );
    assert_eq!(
        size_of::<AckeeEditorApi>(),
        ACKEE_EDITOR_API_FIRST_SIZE as usize + pointer
    );
    assert_eq!(
        ACKEE_EDITOR_API_VERSION, 1,
        "the size grows, the version stays"
    );
}
