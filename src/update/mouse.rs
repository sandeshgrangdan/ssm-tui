//! Mouse handling: the wheel scrolls the panel under the pointer, and a click
//! picks a list item or a panel. No need to switch panels with the keyboard.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::app::{App, SelectedTab, Service};

/// Lines the details panel moves per wheel step.
const WHEEL_LINES: isize = 3;

pub fn update(app: &mut App, event: MouseEvent) {
    // The wheel scrolls the help page while it is open.
    if app.show_help {
        match event.kind {
            MouseEventKind::ScrollDown => app.scroll_help(WHEEL_LINES as i16),
            MouseEventKind::ScrollUp => app.scroll_help(-(WHEEL_LINES as i16)),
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
}
