//! The views: the application's top-level places, in the daily loop's order,
//! and the view each screen belongs to.

use cli_ui::View;
use ratatui::text::Line;

use crate::app::screens::ScreenKind;
use crate::ui::theme::Palette;

pub const VIEWS: [ScreenKind; 9] = [
    ScreenKind::Home,
    ScreenKind::Timer,
    ScreenKind::Week,
    ScreenKind::Progress,
    ScreenKind::Review,
    ScreenKind::Inbox,
    ScreenKind::Books,
    ScreenKind::Notes,
    ScreenKind::Activities,
];

impl ScreenKind {
    /// The view this screen is drawn under: itself for a view, the view it
    /// was reached from for a screen inside one, none for sign-in.
    pub fn view(self) -> Option<ScreenKind> {
        use ScreenKind::*;
        match self {
            Login => None,
            BookDetail => Some(Books),
            ActivityNew => Some(Activities),
            Settings => Some(Timer),
            Audit => Some(Progress),
            Connect => Some(Inbox),
            Queue => Some(Home),
            view => Some(view),
        }
    }
}

/// The view after the one `kind` is drawn under, the first after the last.
pub fn next(kind: ScreenKind) -> ScreenKind {
    step(kind, 1)
}

/// The view before the one `kind` is drawn under, the last before the first.
pub fn previous(kind: ScreenKind) -> ScreenKind {
    step(kind, VIEWS.len() - 1)
}

fn step(kind: ScreenKind, by: usize) -> ScreenKind {
    VIEWS[(position(kind).unwrap_or(0) + by) % VIEWS.len()]
}

fn position(kind: ScreenKind) -> Option<usize> {
    let view = kind.view()?;
    VIEWS.iter().position(|v| *v == view)
}

/// The view row for a screen of `kind` in `cols` cells; none for a screen
/// drawn under no view.
pub fn row(kind: ScreenKind, cols: usize, palette: &Palette) -> Option<Line<'static>> {
    let selected = position(kind)?;
    let views: Vec<View<'static>> = VIEWS.iter().map(|v| View::new(v.title())).collect();
    Some(cli_ui::view_tabs(&views, selected, Some(cols), palette))
}

#[cfg(test)]
mod tests {
    //! The views and how a person moves between them: the row names the
    //! top-level places with the one on screen selected, a screen inside a
    //! view selects its parent so the row never loses its place, and `g t`
    //! and `g T` walk the row in a ring.

    use super::*;
    use cli_ui::Theme;

    fn coloured() -> Palette {
        crate::ui::theme::tests::coloured()
    }

    /// The text of the selected ribbon: the one filled with the accent.
    fn selected(line: &Line<'_>) -> String {
        let accent = coloured().accent();
        line.spans
            .iter()
            .filter(|span| span.style.bg == Some(accent))
            .map(|span| span.content.trim().to_string())
            .collect()
    }

    fn names(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn the_view_row_names_the_top_level_places_with_the_current_one_selected() {
        let line = row(ScreenKind::Week, 200, &coloured()).unwrap();
        let text = names(&line);
        let mut at = 0;
        for name in [
            "Home",
            "Timer",
            "Week",
            "Progress",
            "Review",
            "Inbox",
            "Books",
            "Notes",
            "Activities",
        ] {
            let found = text[at..]
                .find(name)
                .unwrap_or_else(|| panic!("{name} in {text}"));
            at += found + name.len();
        }
        assert_eq!(selected(&line), "Week");
    }

    #[test]
    fn a_screen_inside_a_view_selects_its_parent() {
        for (screen, parent) in [
            (ScreenKind::BookDetail, "Books"),
            (ScreenKind::ActivityNew, "Activities"),
            (ScreenKind::Settings, "Timer"),
            (ScreenKind::Audit, "Progress"),
            (ScreenKind::Connect, "Inbox"),
            (ScreenKind::Queue, "Home"),
        ] {
            let line = row(screen, 200, &coloured()).unwrap();
            assert_eq!(selected(&line), parent, "{screen:?}");
        }
    }

    #[test]
    fn sign_in_has_no_view_row() {
        assert!(row(ScreenKind::Login, 200, &coloured()).is_none());
    }

    #[test]
    fn a_narrow_view_row_keeps_the_selected_name_whole() {
        let line = row(ScreenKind::Activities, 40, &coloured()).unwrap();
        assert_eq!(selected(&line), "Activities");
    }

    #[test]
    fn the_next_view_follows_the_row_and_wraps_after_the_last() {
        let mut at = ScreenKind::Home;
        let mut walked = vec![at];
        for _ in 0..VIEWS.len() {
            at = next(at);
            walked.push(at);
        }
        assert_eq!(&walked[..VIEWS.len()], &VIEWS[..]);
        assert_eq!(at, ScreenKind::Home);
        assert_eq!(next(ScreenKind::BookDetail), ScreenKind::Notes);
    }

    #[test]
    fn the_previous_view_walks_the_row_back_and_wraps_before_the_first() {
        assert_eq!(previous(ScreenKind::Home), ScreenKind::Activities);
        assert_eq!(previous(ScreenKind::Timer), ScreenKind::Home);
        assert_eq!(previous(ScreenKind::Audit), ScreenKind::Week);
    }
}
