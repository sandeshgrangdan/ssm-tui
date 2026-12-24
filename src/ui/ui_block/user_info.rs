use super::status::{cut_line, prod_tag, read_only_tag};
use crate::app::{aws::session::Identity, history::describe_user, App, Service};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

/// The key hints, most useful first. The panel shows as many rows of them
/// as it has left; the help page lists every key.
///
/// Each row fits in the 37 columns that the panel has on a screen of 80.
/// In read-only mode the keys that write are left out.
fn key_hints(app: &App) -> Vec<String> {
    let mouse = if app.mouse_enabled { "on" } else { "off" };
    let rows: &[&str] = match (app.service, app.session.read_only) {
        (Service::ParameterStore, false) => &[
            "<a> Add  <e> Edit  <Ctrl-d> Delete",
            "<D> Duplicate  <C> Compare  <y> Copy",
            "<r> Reload  <?> Help  <Tab> Secrets",
            "<s> Sort  <H> History  <m> Mouse: {mouse}",
            "<c> Copy menu  <z> Copy view",
        ],
        (Service::ParameterStore, true) => &[
            "<H> History  <y> Copy  <z> Copy view",
            "<r> Reload  <?> Help  <Tab> Secrets",
            "<C> Compare  <m> Mouse: {mouse}",
            "<s> Sort  <c> Copy menu",
        ],
        (Service::SecretsManager, false) => &[
            "<a> Add  <e> Edit  <Ctrl-d> Delete",
            "<v> Show/hide  <y> Copy  <?> Help",
            "<r> Reload  <Tab> Parameter Store",
            "<C> Compare  <H> History  <p> View",
            "<D> Duplicate  <z> Copy view",
            "<s> Sort  <c> Copy menu",
        ],
        (Service::SecretsManager, true) => &[
            "<v> Show/hide  <y> Copy  <?> Help",
            "<r> Reload  <Tab> Parameter Store",
            "<H> History  <p> View  <z> Copy view",
            "<C> Compare  <s> Sort  <m> Mouse: {mouse}",
        ],
    };
    rows.iter()
        .map(|row| row.replace("{mouse}", mouse))
        .collect()
}

/// The header on the right: where this session works (account, region, who
/// is signed in, profile), what kind of session it is (production,
/// read-only), the service on screen and the most useful keys.
pub fn render_user_info(app: &mut App, f: &mut Frame, layout: Rect) {
    let label = Style::default().fg(Color::LightYellow);
    let session = &app.session;

    // Nothing is shown that AWS did not say: no account and no name are
    // guessed from the profile.
    let (account, user) = match &session.identity {
        Identity::Checking => (String::from("checking…"), String::from("checking…")),
        Identity::Unknown => (String::from("unknown"), String::from("unknown")),
        Identity::Known { account, arn } => (account.clone(), describe_user(arn)),
    };
    let region = session.region.clone().unwrap_or_default();

    let mut text: Vec<Line> = vec![
        Line::from(vec![
            Span::styled("Account: ", label),
            account.light_green().bold(),
            Span::raw("  "),
            region.light_green().bold(),
        ]),
        Line::from(vec![
            Span::styled("User: ", label),
            user.light_green().bold(),
        ]),
    ];

    // The tags come first on their row: when the row is too long, it is the
    // profile name that is cut, not a tag.
    let mut marks: Vec<Span> = vec![];
    if session.is_production() {
        marks.extend([prod_tag(), Span::raw(" ")]);
    }
    if session.read_only {
        marks.extend([read_only_tag(), Span::raw(" ")]);
    }
    if let Some(profile) = &session.profile {
        marks.push(Span::styled("Profile: ", label));
        marks.push(profile.clone().light_green().bold());
    }
    // With that row the panel holds one row more than it has. The empty
    // row at its foot goes then, not a row of key hints.
    let crowded = !marks.is_empty();
    if crowded {
        text.push(Line::from(marks));
    }

    text.push(Line::from(vec![
        Span::styled("Service: ", label),
        app.service.label().light_magenta().bold(),
    ]));

    let block = Block::default()
        .borders(Borders::RIGHT)
        .border_type(BorderType::QuadrantInside)
        .padding(Padding::new(1, 1, 1, if crowded { 0 } else { 1 }));
    let inner = block.inner(layout);

    // The rows that are left go to the key hints.
    let room = (inner.height as usize).saturating_sub(text.len());
    text.extend(key_hints(app).into_iter().take(room).map(Line::from));

    // One row for each line: a long line is cut, never wrapped.
    let width = inner.width as usize;
    let text: Vec<Line> = text.into_iter().map(|line| cut_line(line, width)).collect();

    f.render_widget(
        Paragraph::new(text)
            .block(block)
            .style(Style::default().fg(Color::Green))
            .alignment(Alignment::Left),
        layout,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Args;

    #[test]
    fn every_row_of_key_hints_fits_the_panel_of_a_screen_of_80_columns() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            for read_only in [false, true] {
                let mut app = App::new(Args {
                    service,
                    read_only,
                    no_mouse: true,
                    ..Args::default()
                });
                let hints = key_hints(&app);
                // The first three rows name the help and the other
                // service: they stay when a small panel shows no more.
                let first_three = hints[..3].join(" ");
                assert!(first_three.contains("<?> Help"), "{first_three}");
                assert!(first_three.contains("<Tab> "), "{first_three}");
                assert!(first_three.contains("<r> Reload"), "{first_three}");
                for row in &hints {
                    assert!(row.chars().count() <= 37, "{row}");
                }
                app.mouse_enabled = true;
                assert!(key_hints(&app).iter().all(|row| !row.contains('{')));
            }
        }
    }

    #[test]
    fn in_read_only_mode_the_hints_leave_out_the_keys_that_write() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let hints = |read_only: bool| {
                key_hints(&App::new(Args {
                    service,
                    read_only,
                    ..Args::default()
                }))
                .join(" ")
            };
            for key in ["<a> Add", "<e> Edit", "<Ctrl-d> Delete", "<D> Duplicate"] {
                assert!(hints(false).contains(key), "{key}");
                assert!(!hints(true).contains(key), "{key}");
            }
        }
    }
}
