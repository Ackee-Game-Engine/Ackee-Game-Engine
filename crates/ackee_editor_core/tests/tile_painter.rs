//! The Tiles panel's painter through the headless editor core (Phase 58a): the brush, the
//! rectangle, the fill, the picker, terrain painting and the rule-aware eraser, each stroke
//! one undo step, the live map changed in place and drawn again through its chunk cache.

use std::path::{Path, PathBuf};

use ackee_2d::tilemap::{EMPTY, TileLayer};
use ackee_editor_core::picking::Ray;
use ackee_editor_core::tile_painter::{
    self, TilePainter, TileRedraw, TileTool, cell_corners, cell_under, palette,
};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::two_d::{Tilemap2d, TilemapRender};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A tile set of 64 tiles: plain tiles 0 to 15, then a blob terrain from 16.
const TILESET: &str = r#"(
    sheet: "tiles.png",
    tile_size: (16, 16),
    columns: 8,
    count: 64,
    tiles: { 3: (collision: Full) },
    terrains: [(name: "grass", rule: Blob, first: 16)],
)"#;

/// A private directory with the tile set and a scene of one empty tilemap, moved off the
/// origin.
fn stage(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tiles.tileset.ron"), TILESET).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Map"), transform: (translation: (10.0, 5.0, 0.0)),
     tilemap: Some((tileset: "tiles.tileset.ron", layers: [(name: "ground", collision: true), (name: "deco", layer: 1)]))),
])"#,
    )
    .unwrap();
    dir
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap()
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

/// The document's layer.
fn layer(editor: &Editor, entity: Entity, name: &str) -> TileLayer {
    editor
        .description(entity)
        .and_then(|d| d.tilemap)
        .and_then(|m| m.layer(name).cloned())
        .unwrap()
}

/// The live map's drawing equals one built from scratch from the document's map.
fn drawn_as_documented(editor: &Editor, entity: Entity) {
    let state = editor.world().get::<Tilemap2d>(entity).unwrap();
    assert_eq!(
        Some(&state.map),
        editor.description(entity).and_then(|d| d.tilemap).as_ref()
    );
    assert_eq!(
        editor.world().get::<TilemapRender>(entity).unwrap(),
        &state.render(0.0)
    );
}

fn redraw(editor: &Editor) -> TileRedraw {
    *editor.world().resource::<TileRedraw>().expect("a redraw")
}

#[test]
fn a_brush_drag_is_one_undo_step_and_redraws_only_its_chunk() {
    let dir = stage("tile_painter_brush");
    let mut editor = open(&dir);
    let map = find(&editor, "Map");
    let mut painter = TilePainter::default();
    painter.tool = TileTool::Rect;
    painter.tile = 3;
    // A rectangle across three chunks, painted when the button comes up.
    assert_eq!(painter.press(&mut editor, map, (0, 0)).unwrap(), 0);
    painter.drag(&mut editor, (95, 3)).unwrap();
    assert!(painter.is_painting());
    assert_eq!(painter.preview((95, 3)).len(), 96 * 4);
    assert_eq!(layer(&editor, map, "ground").cells().count(), 0);
    assert_eq!(painter.release(&mut editor).unwrap(), 96 * 4);
    assert_eq!(layer(&editor, map, "ground").cells().count(), 96 * 4);
    assert_eq!(
        editor.history().undo_label(),
        Some("Paint a rectangle of tiles")
    );
    // The map was not spawned again: the same entity, its drawing built through the cache.
    assert_eq!(find(&editor, "Map"), map);
    assert_eq!(redraw(&editor).entity, map);
    drawn_as_documented(&editor, map);

    // A brush drag from (2, 1) to (6, 1) and down to (6, 2): the cells between are painted
    // too, each once, and the drag is one undo step.
    painter.tool = TileTool::Brush;
    painter.tile = 5;
    let steps = editor.history().undo_steps().count();
    assert_eq!(painter.press(&mut editor, map, (2, 1)).unwrap(), 1);
    assert_eq!(painter.drag(&mut editor, (6, 1)).unwrap(), 4);
    assert_eq!(painter.drag(&mut editor, (6, 1)).unwrap(), 0, "no move");
    assert_eq!(painter.drag(&mut editor, (6, 2)).unwrap(), 1);
    painter.release(&mut editor).unwrap();
    assert_eq!(editor.history().undo_steps().count(), steps + 1);
    assert_eq!(editor.history().undo_label(), Some("Paint tiles"));
    let ground = layer(&editor, map, "ground");
    for x in 2..=6 {
        assert_eq!(ground.get(x, 1), 5);
    }
    assert_eq!(
        (ground.get(6, 2), ground.get(1, 1), ground.get(7, 1)),
        (5, 3, 3)
    );
    // Its dabs redrew the one chunk they touched.
    let done = redraw(&editor).redraw;
    assert_eq!((done.chunks_built, done.chunks_dropped), (1, 0));
    assert!(done.tiles_changed);
    drawn_as_documented(&editor, map);

    // Undone, the drag goes as one, and the drawing follows; redone, it comes back.
    editor.undo().unwrap();
    let ground = layer(&editor, map, "ground");
    assert!((2..=6).all(|x| ground.get(x, 1) == 3) && ground.get(6, 2) == 3);
    drawn_as_documented(&editor, map);
    editor.redo().unwrap();
    assert_eq!(layer(&editor, map, "ground").get(4, 1), 5);
    drawn_as_documented(&editor, map);
    assert_eq!(find(&editor, "Map"), map);
}

#[test]
fn a_bigger_brush_paints_a_square_on_the_chosen_layer() {
    let dir = stage("tile_painter_square");
    let mut editor = open(&dir);
    let map = find(&editor, "Map");
    let mut painter = TilePainter::default();
    painter.tile = 9;
    painter.size = 3;
    painter.layer = Some("deco".into());
    assert_eq!(
        painter.square((0, 0)),
        [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (0, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1)
        ]
    );
    // Two dabs a cell apart overlap in six cells, painted once.
    assert_eq!(painter.press(&mut editor, map, (0, 0)).unwrap(), 9);
    assert_eq!(painter.drag(&mut editor, (1, 0)).unwrap(), 3);
    painter.release(&mut editor).unwrap();
    assert_eq!(layer(&editor, map, "deco").cells().count(), 12);
    assert_eq!(layer(&editor, map, "ground").cells().count(), 0);
    // A layer that is not there falls back to the map's first.
    painter.layer = Some("nowhere".into());
    painter.size = 1;
    painter.press(&mut editor, map, (20, 20)).unwrap();
    painter.release(&mut editor).unwrap();
    assert_eq!(layer(&editor, map, "ground").get(20, 20), 9);
    // A tile past the sheet is refused, and changes nothing.
    painter.tile = 64;
    assert!(painter.press(&mut editor, map, (21, 20)).is_err());
    painter.cancel(&mut editor);
    assert_eq!(layer(&editor, map, "ground").get(21, 20), EMPTY);
}

#[test]
fn a_fill_floods_a_region_and_the_picker_takes_its_tile() {
    let dir = stage("tile_painter_fill");
    let mut editor = open(&dir);
    let map = find(&editor, "Map");
    // A ring of tile 3 round an empty 8 × 8 inside.
    for (from, to) in [
        ((0, 0), (9, 0)),
        ((0, 9), (9, 9)),
        ((0, 0), (0, 9)),
        ((9, 0), (9, 9)),
    ] {
        tile_painter::paint(
            &mut editor,
            map,
            "ground",
            &tile_painter::TileStroke::Rect { tile: 3, from, to },
        )
        .unwrap();
    }
    let mut painter = TilePainter::default();
    painter.tool = TileTool::Fill;
    painter.tile = 7;
    assert_eq!(painter.press(&mut editor, map, (5, 5)).unwrap(), 64);
    painter.release(&mut editor).unwrap();
    assert_eq!(editor.history().undo_label(), Some("Fill tiles"));
    let ground = layer(&editor, map, "ground");
    assert_eq!(
        (ground.get(1, 1), ground.get(8, 8), ground.get(0, 5)),
        (7, 7, 3)
    );
    assert_eq!(ground.get(10, 5), EMPTY, "the ring held it");
    drawn_as_documented(&editor, map);

    // The picker takes the tile under it and paints nothing.
    painter.tool = TileTool::Pick;
    painter.tile = 0;
    let steps = editor.history().undo_steps().count();
    painter.press(&mut editor, map, (0, 5)).unwrap();
    painter.release(&mut editor).unwrap();
    assert_eq!(painter.tile, 3);
    assert_eq!(editor.history().undo_steps().count(), steps);
}

#[test]
fn terrain_painting_and_the_rule_aware_eraser_retile_by_the_rule() {
    let dir = stage("tile_painter_terrain");
    let mut editor = open(&dir);
    let map = find(&editor, "Map");
    let set = palette(&editor, map).unwrap().set;
    let mut painter = TilePainter::default();
    painter.tool = TileTool::Terrain;
    painter.terrain = Some("grass".into());
    painter.size = 3;
    // The reference: the same cells painted and erased on a layer by the 2D library.
    let mut reference = TileLayer::new("ground");
    painter.press(&mut editor, map, (10, 10)).unwrap();
    painter.drag(&mut editor, (12, 10)).unwrap();
    painter.release(&mut editor).unwrap();
    for x in 9..=13 {
        for y in 9..=11 {
            reference.paint_terrain(&set, "grass", x, y).unwrap();
        }
    }
    assert_eq!(editor.history().undo_label(), Some("Paint terrain"));
    let ground = layer(&editor, map, "ground");
    assert_eq!(ground.cells().count(), 15);
    for x in 8..=14 {
        for y in 8..=12 {
            assert_eq!(ground.get(x, y), reference.get(x, y), "({x}, {y})");
        }
    }
    // Inside the block the tile is the terrain's full one, and the corners differ from it.
    let full = ground.get(11, 10);
    assert_ne!(full, ground.get(9, 9));

    // The eraser empties the middle and the neighbours choose their tiles again.
    painter.tool = TileTool::Erase;
    painter.size = 1;
    painter.press(&mut editor, map, (11, 10)).unwrap();
    painter.release(&mut editor).unwrap();
    reference.erase(&set, 11, 10);
    assert_eq!(editor.history().undo_label(), Some("Erase tiles"));
    let ground = layer(&editor, map, "ground");
    for x in 8..=14 {
        for y in 8..=12 {
            assert_eq!(ground.get(x, y), reference.get(x, y), "({x}, {y}) erased");
        }
    }
    assert_eq!(ground.get(11, 10), EMPTY);
    drawn_as_documented(&editor, map);
    // Terrain without a terrain chosen is refused.
    painter.tool = TileTool::Terrain;
    painter.terrain = None;
    assert!(painter.press(&mut editor, map, (0, 0)).is_err());
    painter.cancel(&mut editor);
    editor.undo().unwrap();
    assert_eq!(layer(&editor, map, "ground").get(11, 10), full);
}

#[test]
fn the_pointer_finds_its_cell_through_the_maps_transform() {
    let dir = stage("tile_painter_ray");
    let editor = open(&dir);
    let map = find(&editor, "Map");
    // The map sits at (10, 5): cell (2, 3) covers x 12..13 and y 2..1 (rows run down).
    let down = |x: f32, y: f32| Ray {
        origin: Vec3::new(x, y, 10.0),
        direction: Vec3::new(0.0, 0.0, -1.0),
    };
    assert_eq!(cell_under(&editor, map, &down(12.5, 1.5)), Some((2, 3)));
    assert_eq!(cell_under(&editor, map, &down(9.5, 5.5)), Some((-1, -1)));
    let away = Ray {
        origin: Vec3::new(0.0, 0.0, 10.0),
        direction: Vec3::new(0.0, 0.0, 1.0),
    };
    assert_eq!(cell_under(&editor, map, &away), None);
    let corners = cell_corners(&editor, map, (2, 3)).unwrap();
    assert_eq!(corners[0], Vec3::new(12.0, 1.0, 0.0));
    assert_eq!(corners[2], Vec3::new(13.0, 2.0, 0.0));
    // The palette is the map's tile set, its sheet beside it, and its layers and terrains.
    let palette = palette(&editor, map).unwrap();
    assert_eq!(palette.set.count, 64);
    assert_eq!(palette.sheet, editor.asset_root().join("tiles.png"));
    assert_eq!(palette.layers, ["ground", "deco"]);
    assert_eq!(palette.terrains, ["grass"]);
}
