//! Headless regression test for right-click on empty space in a folder pane.
//!
//! Reproduces the widget layout of `VektorApp::render_folder_view`:
//! 1. A full-pane click-sensitive background (`ui.interact(available_rect, ...)`),
//!    registered BEFORE the list.
//! 2. A shrinking vertical `ScrollArea` containing the rows/tiles.
//!
//! Then simulates pointer input and asserts that:
//! * a right-click in the empty area below a short list (or in an empty
//!   folder, or below the tile grid) reaches the background, so the
//!   "New Folder / New File" context menu can be attached there;
//! * a right-click on a row/tile still reaches the row/tile, not the
//!   background.
//!
//! Rows are drawn the way the app draws them (`allocate_exact_size` +
//! painter), NOT with `ui.put`/`Label`: egui's default style has
//! `selectable_labels: true`, which turns labels into click-sensing widgets
//! that would steal the hit-test and mask the behavior under test.

use egui::{Context, PointerButton, Pos2, Rect, RawInput, Sense, pos2, vec2};

#[derive(Default)]
struct FrameSeen {
    bg_rect: Option<Rect>,
    bg_secondary: bool,
    bg_primary: bool,
    row_secondary: bool,
    tile_secondary: bool,
    row_rects: Vec<Rect>,
}

fn screen_input(events: Vec<egui::Event>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))),
        events,
        ..Default::default()
    }
}

/// One egui frame with the List-view layout: background first, then a
/// shrinking ScrollArea with `rows` painter-drawn rows (like the app).
fn run_list_frame(ctx: &Context, events: Vec<egui::Event>, rows: usize, seen: &mut FrameSeen) {
    let out = ctx.run_ui(screen_input(events), |ui| {
        // --- exactly like render_folder_view: background first ---
        let bg = ui.interact(
            ui.available_rect_before_wrap(),
            ui.make_persistent_id("folder_empty_space_bg"),
            Sense::click_and_drag(),
        );
        seen.bg_rect = Some(bg.rect);

        // --- then the list, like the List view mode ---
        egui::ScrollArea::vertical()
            .id_salt("folder_list_scroll")
            .show(ui, |ui| {
                for i in 0..rows {
                    let (rect, resp) = ui.allocate_exact_size(vec2(400.0, 24.0), Sense::click_and_drag());
                    ui.painter().rect_filled(rect, 3.0, ui.visuals().faint_bg_color);
                    seen.row_rects.push(rect);
                    if i == 0 && resp.secondary_clicked() {
                        seen.row_secondary = true;
                    }
                }
            });

        seen.bg_secondary = bg.secondary_clicked();
        seen.bg_primary = bg.clicked();
    });
    out.drop_without_applying_deltas();
}

/// One egui frame with the Tiles-view layout: background, then a shrinking
/// ScrollArea with a wrapped grid of painter-drawn tiles (like the app).
fn run_tiles_frame(ctx: &Context, events: Vec<egui::Event>, tiles: usize, seen: &mut FrameSeen) {
    let out = ctx.run_ui(screen_input(events), |ui| {
        let bg = ui.interact(
            ui.available_rect_before_wrap(),
            ui.make_persistent_id("folder_empty_space_bg"),
            Sense::click_and_drag(),
        );
        seen.bg_rect = Some(bg.rect);

        egui::ScrollArea::vertical().id_salt("tiles").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for i in 0..tiles {
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(96.0, 96.0), Sense::click_and_drag());
                    ui.painter().rect_filled(rect, 6.0, ui.visuals().faint_bg_color);
                    if i == 0 && resp.secondary_clicked() {
                        seen.tile_secondary = true;
                    }
                }
            });
        });

        seen.bg_secondary = bg.secondary_clicked();
    });
    out.drop_without_applying_deltas();
}

/// Simulates a full click the way egui's own tests do: one event per frame
/// (move → press → release). Reports the state seen in the release frame.
fn click(ctx: &Context, pos: Pos2, button: PointerButton, rows: usize, seen: &mut FrameSeen) {
    run_list_frame(ctx, vec![egui::Event::PointerMoved(pos)], rows, seen);
    run_list_frame(
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        rows,
        seen,
    );
    run_list_frame(
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        rows,
        seen,
    );
}

/// The pointer position used for "empty space": well below a short list.
fn empty_space_pos() -> Pos2 {
    pos2(200.0, 400.0)
}

#[test]
fn right_click_on_empty_space_reaches_background_with_few_rows() {
    let ctx = Context::default();
    let mut seen = FrameSeen::default();
    // First frame without input to establish layout: egui hit-tests the
    // pointer events of frame N against the widgets registered in frame N-1.
    run_list_frame(&ctx, vec![], 3, &mut seen);
    assert!(
        seen.bg_rect.is_some_and(|r| r.is_positive()),
        "background rect must be positive"
    );

    click(&ctx, empty_space_pos(), PointerButton::Secondary, 3, &mut seen);
    assert!(
        seen.bg_secondary,
        "background must receive the right-click in empty space below a short list"
    );
}

#[test]
fn right_click_on_empty_space_reaches_background_in_empty_folder() {
    let ctx = Context::default();
    let mut seen = FrameSeen::default();
    run_list_frame(&ctx, vec![], 0, &mut seen);
    click(&ctx, empty_space_pos(), PointerButton::Secondary, 0, &mut seen);
    assert!(
        seen.bg_secondary,
        "background must receive the right-click in an empty folder"
    );
}

#[test]
fn right_click_on_empty_space_reaches_background_below_tiles() {
    let ctx = Context::default();
    let mut seen = FrameSeen::default();
    // Establish the tiles layout.
    run_tiles_frame(&ctx, vec![], 4, &mut seen);
    // Right-click well below the single row of tiles.
    let pos = pos2(200.0, 400.0);
    run_tiles_frame(&ctx, vec![egui::Event::PointerMoved(pos)], 4, &mut seen);
    run_tiles_frame(
        &ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        4,
        &mut seen,
    );
    run_tiles_frame(
        &ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        4,
        &mut seen,
    );
    assert!(
        seen.bg_secondary,
        "background must receive the right-click in empty space below the tile grid"
    );
    assert!(
        !seen.tile_secondary,
        "a tile must not receive the right-click meant for empty space"
    );
}

#[test]
fn left_click_on_empty_space_reaches_background() {
    let ctx = Context::default();
    let mut seen = FrameSeen::default();
    run_list_frame(&ctx, vec![], 3, &mut seen);

    // Left-click (deselect / marquee start) must reach the background too.
    let pos = empty_space_pos();
    run_list_frame(&ctx, vec![egui::Event::PointerMoved(pos)], 3, &mut seen);
    run_list_frame(
        &ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        3,
        &mut seen,
    );
    run_list_frame(
        &ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        3,
        &mut seen,
    );
    assert!(
        seen.bg_primary,
        "background must receive a left-click in empty space (deselect / marquee)"
    );
}

#[test]
fn right_click_in_gap_between_rows_reaches_background() {
    let ctx = Context::default();
    let mut seen = FrameSeen::default();
    run_list_frame(&ctx, vec![], 3, &mut seen);
    assert!(seen.row_rects.len() >= 2, "expected at least two rows");

    // The gap between row 0 and row 1 (item spacing) is still "empty space":
    // on desktop (no touch screen) the ScrollArea registers no drag widget,
    // so the click must fall through to the background.
    let gap_y = (seen.row_rects[0].max.y + seen.row_rects[1].min.y) / 2.0;
    let gap_pos = pos2(seen.row_rects[0].center().x, gap_y);
    assert!(
        gap_y > seen.row_rects[0].max.y,
        "rows must leave a visible gap: {:?}",
        &seen.row_rects[..2]
    );

    run_list_frame(&ctx, vec![egui::Event::PointerMoved(gap_pos)], 3, &mut seen);
    run_list_frame(
        &ctx,
        vec![egui::Event::PointerButton {
            pos: gap_pos,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        3,
        &mut seen,
    );
    run_list_frame(
        &ctx,
        vec![egui::Event::PointerButton {
            pos: gap_pos,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        3,
        &mut seen,
    );
    assert!(
        seen.bg_secondary,
        "right-click in the gap between rows must open the empty-space menu"
    );
}

#[test]
fn right_click_on_row_does_not_hit_background() {
    let ctx = Context::default();
    let mut seen = FrameSeen::default();
    run_list_frame(&ctx, vec![], 3, &mut seen);
    // Row 0 sits at the top of the panel content area.
    click(&ctx, pos2(100.0, 12.0), PointerButton::Secondary, 3, &mut seen);
    assert!(
        seen.row_secondary,
        "right-click on a row must reach the row, not the background"
    );
    assert!(
        !seen.bg_secondary,
        "background must NOT receive the right-click when a row is under the pointer"
    );
}
