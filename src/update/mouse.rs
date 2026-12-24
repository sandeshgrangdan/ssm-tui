//! Mouse handling: the wheel scrolls the panel under the pointer, and a click
//! picks a list item or a panel. No need to switch panels with the keyboard.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::app::{App, SelectedTab, Service};

/// Lines the details panel moves per wheel step.
const WHEEL_LINES: isize = 3;

pub fn update(app: &mut App, event: MouseEvent) {
    // The copy view leaves the mouse to the terminal.
    if app.copy_view {
        return;
    }

    // The wheel scrolls the help page while it is open.
    if app.show_help {
        match event.kind {
            MouseEventKind::ScrollDown => app.scroll_help(WHEEL_LINES as i16),
            MouseEventKind::ScrollUp => app.scroll_help(-(WHEEL_LINES as i16)),
            _ => {}
        }
        return;
    }

    // The wheel scrolls the changes of a save that waits for a look.
    if let Some(review) = app.review.as_mut() {
        match event.kind {
            MouseEventKind::ScrollDown => review.scroll_by(WHEEL_LINES),
            MouseEventKind::ScrollUp => review.scroll_by(-WHEEL_LINES),
            _ => {}
        }
        return;
    }

    // In the compare view the wheel moves through the keys, or scrolls the
    // lines.
    if let Some(comparison) = app.comparison.as_mut() {
        match event.kind {
            MouseEventKind::ScrollDown => comparison.move_by(WHEEL_LINES),
            MouseEventKind::ScrollUp => comparison.move_by(-WHEEL_LINES),
            _ => {}
        }
        return;
    }

    // In the history view the wheel scrolls the changes, or moves through
    // the versions when the pointer is over the version list.
    if let Some(history) = app.history.as_mut() {
        let pointer = Position::new(event.column, event.row);
        let over_versions = history.list_area.contains(pointer);
        match event.kind {
            MouseEventKind::ScrollDown if over_versions => history.next(),
            MouseEventKind::ScrollUp if over_versions => history.previous(),
            MouseEventKind::ScrollDown => history.scroll_by(WHEEL_LINES),
            MouseEventKind::ScrollUp => history.scroll_by(-WHEEL_LINES),
            MouseEventKind::Down(MouseButton::Left) if over_versions => {
                history.focus_content = false;
                // Each version takes two rows, below the border.
                let area = history.list_area;
                if event.row > area.y && event.row + 1 < area.y + area.height {
                    let row = (event.row - area.y - 1) as usize;
                    history.select(history.state.offset() + row / 2);
                }
            }
            // A click on a bar of the chart goes to that version.
            MouseEventKind::Down(MouseButton::Left) if history.chart.area.contains(pointer) => {
                if let Some(index) = history.version_at_chart_column(event.column) {
                    history.select(index);
                }
            }
            MouseEventKind::Down(MouseButton::Left) if history.content_area.contains(pointer) => {
                history.focus_content = true;
            }
            _ => {}
        }
        return;
    }

    // A form or popup covers the panels.
    if app.popup_open() {
        return;
    }

    let pointer = Position::new(event.column, event.row);
    let over_list = app.areas.list.contains(pointer);
    let over_details = app.areas.details.contains(pointer);

    match event.kind {
        MouseEventKind::ScrollDown if over_details => app.scroll_details(WHEEL_LINES),
        MouseEventKind::ScrollUp if over_details => app.scroll_details(-WHEEL_LINES),
        MouseEventKind::ScrollDown if over_list => app.list_next(),
        MouseEventKind::ScrollUp if over_list => app.list_previous(),
        MouseEventKind::Down(MouseButton::Left) if over_details => {
            app.selected_tab = SelectedTab::Details;
        }
        MouseEventKind::Down(MouseButton::Left) if over_list => {
            app.selected_tab = SelectedTab::List;

            // The first and last rows of the panel are its border.
            let list = app.areas.list;
            let inside = event.row > list.y && event.row + 1 < list.y + list.height;
            if inside {
                let first_visible = match app.service {
                    Service::ParameterStore => app.parameter_stores.state.offset(),
                    Service::SecretsManager => app.secrets.state.offset(),
                };
                app.list_select(first_visible + (event.row - list.y - 1) as usize);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Args;
    use crossterm::event::KeyModifiers;
    use ratatui::layout::Rect;

    fn app() -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = (0..5).map(|i| format!("/param/{i}")).collect();
        app.set_ps_list();
        app.areas.list = Rect::new(0, 9, 30, 20);
        app.areas.details = Rect::new(30, 9, 70, 20);
        app.details_lines = 50;
        app
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn wheel_over_details_scrolls_the_content_without_switching_panel() {
        let mut app = app();
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 15));
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 15));
        assert_eq!(app.vertical_scroll, 6);
        assert!(matches!(app.selected_tab, SelectedTab::List));

        update(&mut app, mouse(MouseEventKind::ScrollUp, 50, 15));
        assert_eq!(app.vertical_scroll, 3);
    }

    #[test]
    fn wheel_over_list_moves_the_cursor_even_from_the_details_panel() {
        let mut app = app();
        app.selected_tab = SelectedTab::Details;
        update(&mut app, mouse(MouseEventKind::ScrollDown, 5, 15));
        update(&mut app, mouse(MouseEventKind::ScrollDown, 5, 15));
        assert_eq!(app.selected_ps_name().unwrap(), "/param/1");
        update(&mut app, mouse(MouseEventKind::ScrollUp, 5, 15));
        assert_eq!(app.selected_ps_name().unwrap(), "/param/0");
        assert!(matches!(app.selected_tab, SelectedTab::Details));
    }

    #[test]
    fn wheel_outside_the_panels_does_nothing() {
        let mut app = app();
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 2));
        assert_eq!(app.vertical_scroll, 0);
        assert!(app.selected_ps_name().is_none());
    }

    #[test]
    fn click_picks_the_list_item_under_the_pointer() {
        let mut app = app();
        app.selected_tab = SelectedTab::Details;
        // Row 9 is the border, so row 12 is the third item.
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 12),
        );
        assert_eq!(app.selected_ps_name().unwrap(), "/param/2");
        assert!(matches!(app.selected_tab, SelectedTab::List));

        // A click below the last item or on the border changes nothing.
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 20),
        );
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 9),
        );
        assert_eq!(app.selected_ps_name().unwrap(), "/param/2");
    }

    #[test]
    fn click_on_details_focuses_that_panel() {
        let mut app = app();
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 50, 15),
        );
        assert!(matches!(app.selected_tab, SelectedTab::Details));
    }

    #[test]
    fn wheel_scrolls_the_help_page_while_it_is_open() {
        let mut app = app();
        app.show_help = true;
        app.help_max_scroll = 4;
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 15));
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 15));
        assert_eq!(app.help_scroll, 4);
        assert_eq!(app.vertical_scroll, 0);
        update(&mut app, mouse(MouseEventKind::ScrollUp, 50, 15));
        assert_eq!(app.help_scroll, 1);
    }

    #[test]
    fn mouse_works_inside_the_history_view() {
        use crate::app::history::{History, HistoryEntry};

        let entry = |label: &str, value: &str| HistoryEntry {
            id: String::new(),
            label: label.to_string(),
            date: String::new(),
            user: None,
            tags: vec![],
            is_current: label == "v3",
            details: vec![],
            value: Ok(value.to_string()),
        };
        let mut app = app();
        let mut history = History::new(
            Service::ParameterStore,
            "/app",
            vec![
                entry("v3", "1\n2\n3\n4\n5\n6\n7\n8"),
                entry("v2", "1"),
                entry("v1", ""),
            ],
        );
        history.list_area = Rect::new(2, 2, 30, 20);
        history.content_area = Rect::new(32, 2, 60, 20);
        app.history = Some(history);

        // Wheel over the changes scrolls them and leaves the list alone.
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 10));
        let history = app.history.as_ref().unwrap();
        assert_eq!((history.scroll, history.state.selected()), (3, Some(0)));
        assert_eq!(app.vertical_scroll, 0);

        // Wheel over the versions moves to an older version.
        update(&mut app, mouse(MouseEventKind::ScrollDown, 5, 10));
        assert_eq!(app.history.as_ref().unwrap().state.selected(), Some(1));

        // A click on the third version (rows 7 and 8) selects it.
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 7),
        );
        assert_eq!(app.history.as_ref().unwrap().state.selected(), Some(2));

        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 50, 10),
        );
        assert!(app.history.as_ref().unwrap().focus_content);

        // A click on the first bar of the chart selects the oldest version,
        // and the next bar the one after it.
        let history = app.history.as_mut().unwrap();
        history.chart = crate::app::history::ChartPlace {
            area: Rect::new(32, 2, 60, 9),
            gutter: 5,
            slot: 7,
            first: 0,
            count: 3,
        };
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 38, 5),
        );
        assert_eq!(app.history.as_ref().unwrap().state.selected(), Some(2));
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 45, 5),
        );
        assert_eq!(app.history.as_ref().unwrap().state.selected(), Some(1));
    }

    #[test]
    fn mouse_is_ignored_while_a_popup_is_open() {
        let mut app = app();
        app.add_ps.0 = true;
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 15));
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 12),
        );
        assert_eq!(app.vertical_scroll, 0);
        assert!(app.selected_ps_name().is_none());
    }

    #[test]
    fn mouse_is_ignored_while_the_copy_menu_is_open() {
        let mut app = app();
        app.list_select(1);
        app.open_copy_menu();
        update(&mut app, mouse(MouseEventKind::ScrollDown, 5, 15));
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 15));
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 13),
        );
        assert_eq!(app.selected_ps_name().unwrap(), "/param/1");
        assert_eq!(app.vertical_scroll, 0);
        assert!(app.copy_menu.is_some());
    }

    #[test]
    fn the_wheel_scrolls_the_changes_of_a_save_that_waits_and_nothing_under_it() {
        use crate::app::save::{
            fake::{edit, FakeAws},
            Review,
        };

        let mut app = app();
        app.list_select(2);
        let fake = FakeAws::holding("A=1", 3);
        let mut review = Review::new(edit(&fake, "/param/2", "A=1", 3, "A=2"));
        review.max_scroll = 10;
        app.review = Some(review);

        // Over the list, over the details: it is always the box that scrolls.
        update(&mut app, mouse(MouseEventKind::ScrollDown, 5, 12));
        update(&mut app, mouse(MouseEventKind::ScrollDown, 50, 12));
        assert_eq!(app.review.as_ref().unwrap().scroll, 6);
        update(&mut app, mouse(MouseEventKind::ScrollUp, 50, 12));
        assert_eq!(app.review.as_ref().unwrap().scroll, 3);
        assert_eq!(app.parameter_stores.state.selected(), Some(2));
        assert_eq!(app.vertical_scroll, 0);

        // A click selects nothing under the box.
        update(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 10),
        );
        assert_eq!(app.parameter_stores.state.selected(), Some(2));
    }
}
