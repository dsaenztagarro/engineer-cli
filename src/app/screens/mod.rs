//! Screen routing. Each screen is a self-contained reducer + renderer.

use std::path::PathBuf;

use crossterm::event::KeyEvent;
use jiff::{ToSpan, Zoned};
use ratatui::layout::Rect;
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;

use crate::api::ApiClient;
use crate::app::action::Action;
use crate::app::footer::Keys;
use crate::queue::{QueueStore, QueuedClient};
use crate::ui::theme::Palette;
use cli_ui::Level;

pub mod activities;
pub mod activity_new;
pub mod audit;
pub mod book_detail;
pub mod books;
pub mod connect;
pub mod home;
pub mod inbox;
pub mod login;
pub mod notes;
pub mod progress;
pub mod queue;
pub mod review;
pub mod settings;
pub mod timer;
pub mod week;

pub(crate) fn iso_week_for_offset(offset: i32) -> String {
    let today = Zoned::now().date();
    let target = today
        .checked_add((offset as i64 * 7).days())
        .unwrap_or(today);
    let iso = target.iso_week_date();
    format!("{:04}-W{:02}", iso.year(), iso.week())
}

pub(crate) fn week_param(offset: i32) -> Option<String> {
    (offset != 0).then(|| iso_week_for_offset(offset))
}

/// `s` padded to `width` cells, or cut to them ending in the palette's ellipsis.
pub(crate) fn pad_or_truncate(s: &str, width: usize, palette: &Palette) -> String {
    let len = s.chars().count();
    if len > width {
        let mut out: String = s.chars().take(width.saturating_sub(1)).collect();
        out.push_str(palette.ellipsis());
        out
    } else {
        format!("{s:<width$}")
    }
}

/// `None` is the shared XDG queue and cache; tests pass scratch paths so a
/// spawned write never touches the real queue.
pub(crate) type QueuePaths = Option<(PathBuf, PathBuf)>;

pub(crate) fn open_queued(
    api: &ApiClient,
    paths: &QueuePaths,
) -> Result<QueuedClient, crate::queue::QueueError> {
    match paths {
        Some((queue, cache)) => Ok(QueuedClient::with_paths(
            api,
            QueueStore::at(queue.clone()),
            cache.clone(),
        )),
        None => QueuedClient::new(api),
    }
}

pub(crate) fn notify_seam_error(
    tx: &UnboundedSender<Action>,
    context: &str,
    e: impl std::fmt::Display,
) {
    let _ = tx.send(Action::Notify {
        level: Level::Error,
        text: format!("{context}: {e}"),
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenKind {
    Login,
    Home,
    Books,
    BookDetail,
    ActivityNew,
    Activities,
    Progress,
    Timer,
    Notes,
    Review,
    Settings,
    Audit,
    Week,
    Inbox,
    Connect,
    Queue,
}

impl ScreenKind {
    /// Every screen the application defines.
    #[cfg(test)]
    pub const ALL: [ScreenKind; 16] = [
        Self::Login,
        Self::Home,
        Self::Books,
        Self::BookDetail,
        Self::ActivityNew,
        Self::Activities,
        Self::Progress,
        Self::Timer,
        Self::Notes,
        Self::Review,
        Self::Settings,
        Self::Audit,
        Self::Week,
        Self::Inbox,
        Self::Connect,
        Self::Queue,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Login => "Sign in",
            Self::Home => "Home",
            Self::Books => "Books",
            Self::BookDetail => "Book",
            Self::ActivityNew => "New activity",
            Self::Activities => "Activities",
            Self::Progress => "Progress",
            Self::Timer => "Timer",
            Self::Notes => "Notes",
            Self::Review => "Review",
            Self::Settings => "Settings · Timer",
            Self::Audit => "Progress · Segment audit",
            Self::Week => "Week",
            Self::Inbox => "Inbox",
            Self::Connect => "Connect",
            Self::Queue => "Queue",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenMode {
    Normal,
    Insert,
}

pub enum Screen {
    Login(login::Login),
    Home(home::Home),
    Books(books::Books),
    BookDetail(book_detail::BookDetail),
    ActivityNew(activity_new::ActivityNew),
    Activities(activities::Activities),
    Progress(progress::Progress),
    Timer(timer::Timer),
    Notes(notes::Notes),
    // Boxed: the review screen holds three stages' worth of state (dashboard,
    // sitting, browse), making it much larger than the other variants.
    Review(Box<review::Review>),
    Settings(settings::Settings),
    Audit(audit::Audit),
    Week(week::Week),
    Inbox(inbox::Inbox),
    Connect(connect::Connect),
    Queue(queue::Queue),
}

impl Screen {
    pub fn new(kind: ScreenKind) -> Self {
        match kind {
            ScreenKind::Login => Self::Login(login::Login::default()),
            ScreenKind::Home => Self::Home(home::Home::default()),
            ScreenKind::Books => Self::Books(books::Books::default()),
            ScreenKind::BookDetail => Self::BookDetail(book_detail::BookDetail::default()),
            ScreenKind::ActivityNew => Self::ActivityNew(activity_new::ActivityNew::default()),
            ScreenKind::Activities => Self::Activities(activities::Activities::default()),
            ScreenKind::Progress => Self::Progress(progress::Progress::default()),
            ScreenKind::Timer => Self::Timer(timer::Timer::default()),
            ScreenKind::Notes => Self::Notes(notes::Notes::default()),
            ScreenKind::Review => Self::Review(Box::default()),
            ScreenKind::Settings => Self::Settings(settings::Settings::default()),
            ScreenKind::Audit => Self::Audit(audit::Audit::default()),
            ScreenKind::Week => Self::Week(week::Week::default()),
            ScreenKind::Inbox => Self::Inbox(inbox::Inbox::default()),
            ScreenKind::Connect => Self::Connect(connect::Connect::default()),
            ScreenKind::Queue => Self::Queue(queue::Queue::default()),
        }
    }

    pub fn kind(&self) -> ScreenKind {
        match self {
            Self::Login(_) => ScreenKind::Login,
            Self::Home(_) => ScreenKind::Home,
            Self::Books(_) => ScreenKind::Books,
            Self::BookDetail(_) => ScreenKind::BookDetail,
            Self::ActivityNew(_) => ScreenKind::ActivityNew,
            Self::Activities(_) => ScreenKind::Activities,
            Self::Progress(_) => ScreenKind::Progress,
            Self::Timer(_) => ScreenKind::Timer,
            Self::Notes(_) => ScreenKind::Notes,
            Self::Review(_) => ScreenKind::Review,
            Self::Settings(_) => ScreenKind::Settings,
            Self::Audit(_) => ScreenKind::Audit,
            Self::Week(_) => ScreenKind::Week,
            Self::Inbox(_) => ScreenKind::Inbox,
            Self::Connect(_) => ScreenKind::Connect,
            Self::Queue(_) => ScreenKind::Queue,
        }
    }

    pub fn title(&self) -> &'static str {
        self.kind().title()
    }

    pub fn on_enter(&mut self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        match self {
            Self::Login(s) => s.on_enter(api, tx),
            Self::Home(s) => s.on_enter(api, tx),
            Self::Books(s) => s.on_enter(api, tx),
            Self::BookDetail(s) => s.on_enter(api, tx),
            Self::ActivityNew(s) => s.on_enter(api, tx),
            Self::Activities(s) => s.on_enter(api, tx),
            Self::Progress(s) => s.on_enter(api, tx),
            Self::Timer(s) => s.on_enter(api, tx),
            Self::Notes(s) => s.on_enter(api, tx),
            Self::Review(s) => s.on_enter(api, tx),
            Self::Settings(s) => s.on_enter(api, tx),
            Self::Audit(s) => s.on_enter(api, tx),
            Self::Week(s) => s.on_enter(api, tx),
            Self::Inbox(s) => s.on_enter(api, tx),
            Self::Connect(s) => s.on_enter(api, tx),
            Self::Queue(s) => s.on_enter(api, tx),
        }
    }

    pub fn intercept_key(&mut self, key: KeyEvent) -> Option<Action> {
        match self {
            Self::Login(s) => s.intercept_key(key),
            Self::ActivityNew(s) => s.intercept_key(key),
            Self::Books(s) => s.intercept_key(key),
            Self::BookDetail(s) => s.intercept_key(key),
            Self::Activities(s) => s.intercept_key(key),
            Self::Progress(s) => s.intercept_key(key),
            Self::Timer(s) => s.intercept_key(key),
            Self::Notes(s) => s.intercept_key(key),
            Self::Review(s) => s.intercept_key(key),
            Self::Week(s) => s.intercept_key(key),
            Self::Inbox(s) => s.intercept_key(key),
            Self::Connect(s) => s.intercept_key(key),
            Self::Queue(s) => s.intercept_key(key),
            Self::Home(_) | Self::Settings(_) | Self::Audit(_) => None,
        }
    }

    pub async fn handle(
        &mut self,
        action: Action,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        match self {
            Self::Login(s) => s.handle(action, api, tx).await,
            Self::Home(s) => s.handle(action, api, tx).await,
            Self::Books(s) => s.handle(action, api, tx).await,
            Self::BookDetail(s) => s.handle(action, api, tx).await,
            Self::ActivityNew(s) => s.handle(action, api, tx).await,
            Self::Activities(s) => s.handle(action, api, tx).await,
            Self::Progress(s) => s.handle(action, api, tx).await,
            Self::Timer(s) => s.handle(action, api, tx).await,
            Self::Notes(s) => s.handle(action, api, tx).await,
            Self::Review(s) => s.handle(action, api, tx).await,
            Self::Settings(s) => s.handle(action, api, tx).await,
            Self::Audit(s) => s.handle(action, api, tx).await,
            Self::Week(s) => s.handle(action, api, tx).await,
            Self::Inbox(s) => s.handle(action, api, tx).await,
            Self::Connect(s) => s.handle(action, api, tx).await,
            Self::Queue(s) => s.handle(action, api, tx).await,
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        match self {
            Self::Login(s) => s.render(frame, area, palette),
            Self::Home(s) => s.render(frame, area, palette),
            Self::Books(s) => s.render(frame, area, palette),
            Self::BookDetail(s) => s.render(frame, area, palette),
            Self::ActivityNew(s) => s.render(frame, area, palette),
            Self::Activities(s) => s.render(frame, area, palette),
            Self::Progress(s) => s.render(frame, area, palette),
            Self::Timer(s) => s.render(frame, area, palette),
            Self::Notes(s) => s.render(frame, area, palette),
            Self::Review(s) => s.render(frame, area, palette),
            Self::Settings(s) => s.render(frame, area, palette),
            Self::Audit(s) => s.render(frame, area, palette),
            Self::Week(s) => s.render(frame, area, palette),
            Self::Inbox(s) => s.render(frame, area, palette),
            Self::Connect(s) => s.render(frame, area, palette),
            Self::Queue(s) => s.render(frame, area, palette),
        }
    }

    /// Every state of a screen of `kind` in which a field, a picker or a
    /// prompt owns the keyboard; the match makes a new screen say which it has.
    #[cfg(test)]
    pub fn owned_states(kind: ScreenKind) -> Vec<Screen> {
        fn each<S>(states: Vec<S>, screen: fn(S) -> Screen) -> Vec<Screen> {
            states.into_iter().map(screen).collect()
        }
        match kind {
            ScreenKind::Login => each(login::Login::owned_states(), Self::Login),
            ScreenKind::Books => each(books::Books::owned_states(), Self::Books),
            ScreenKind::BookDetail => {
                each(book_detail::BookDetail::owned_states(), Self::BookDetail)
            }
            ScreenKind::ActivityNew => {
                each(activity_new::ActivityNew::owned_states(), Self::ActivityNew)
            }
            ScreenKind::Activities => {
                each(activities::Activities::owned_states(), Self::Activities)
            }
            ScreenKind::Progress => each(progress::Progress::owned_states(), Self::Progress),
            ScreenKind::Timer => each(timer::Timer::owned_states(), Self::Timer),
            ScreenKind::Notes => each(notes::Notes::owned_states(), Self::Notes),
            ScreenKind::Review => each(review::Review::owned_states(), |s| {
                Self::Review(Box::new(s))
            }),
            ScreenKind::Week => each(week::Week::owned_states(), Self::Week),
            ScreenKind::Inbox => each(inbox::Inbox::owned_states(), Self::Inbox),
            ScreenKind::Connect => each(connect::Connect::owned_states(), Self::Connect),
            ScreenKind::Home | ScreenKind::Settings | ScreenKind::Audit | ScreenKind::Queue => {
                Vec::new()
            }
        }
    }

    /// The keys the screen offers now.
    pub fn keys(&self) -> Keys {
        match self {
            Self::Login(s) => s.keys(),
            Self::Home(_) => Keys::new()
                .act("r", "refresh")
                .act("a", "+activity")
                .act("i", "inbox")
                .act("c", "+note")
                .always(":", "cmd")
                .always("q", "quit"),
            Self::Books(s) => s.keys(),
            Self::BookDetail(s) => s.keys(),
            Self::ActivityNew(s) => s.keys(),
            Self::Activities(s) => s.keys(),
            Self::Progress(s) => s.keys(),
            Self::Timer(s) => s.keys(),
            Self::Notes(s) => s.keys(),
            Self::Review(s) => s.keys(),
            Self::Settings(s) => s.keys(),
            Self::Audit(s) => s.keys(),
            Self::Week(s) => s.keys(),
            Self::Inbox(s) => s.keys(),
            Self::Connect(s) => s.keys(),
            Self::Queue(s) => s.keys(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::{coloured, piped};

    /// A guard on the source, not a behaviour: a test that walks every
    /// screen walks `ScreenKind::ALL`, so a screen missing from it would go
    /// untested without anything failing.
    #[test]
    fn every_screen_kind_is_in_all() {
        let source = include_str!("mod.rs");
        let body = source
            .split("pub enum ScreenKind {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("the enum is declared here");
        let declared: Vec<&str> = body
            .split(',')
            .map(str::trim)
            .filter(|variant| !variant.is_empty())
            .collect();
        let listed: Vec<String> = ScreenKind::ALL.iter().map(|k| format!("{k:?}")).collect();
        assert_eq!(declared, listed);
    }

    /// A guard on the source, not a behaviour: the ownership tests walk
    /// `Screen::owned_states`, a list kept by hand, so a screen whose `keys`
    /// gains a state that owns the keyboard must list a state that draws it.
    #[test]
    fn every_state_that_owns_the_keyboard_is_listed_for_the_ownership_tests() {
        for kind in ScreenKind::ALL {
            let source = match kind {
                ScreenKind::Login => include_str!("login.rs"),
                ScreenKind::Home => include_str!("home.rs"),
                ScreenKind::Books => include_str!("books.rs"),
                ScreenKind::BookDetail => include_str!("book_detail.rs"),
                ScreenKind::ActivityNew => include_str!("activity_new.rs"),
                ScreenKind::Activities => include_str!("activities.rs"),
                ScreenKind::Progress => include_str!("progress.rs"),
                ScreenKind::Timer => include_str!("timer.rs"),
                ScreenKind::Notes => include_str!("notes.rs"),
                ScreenKind::Review => include_str!("review.rs"),
                ScreenKind::Settings => include_str!("settings.rs"),
                ScreenKind::Audit => include_str!("audit.rs"),
                ScreenKind::Week => include_str!("week.rs"),
                ScreenKind::Inbox => include_str!("inbox.rs"),
                ScreenKind::Connect => include_str!("connect.rs"),
                ScreenKind::Queue => include_str!("queue.rs"),
            };
            let code = source.split("mod tests {").next().unwrap();
            let sites =
                code.matches("Keys::owned()").count() + code.matches("Keys::search()").count();
            let footers: std::collections::BTreeSet<String> = Screen::owned_states(kind)
                .iter()
                .map(|state| state.keys().text())
                .collect();
            assert!(
                footers.len() >= sites,
                "{kind:?}: {sites} states own the keyboard, {} are listed",
                footers.len()
            );
        }
    }

    #[test]
    fn a_week_offset_steps_whole_iso_weeks_from_this_one() {
        let iso = |d: jiff::civil::Date| {
            let w = d.iso_week_date();
            format!("{:04}-W{:02}", w.year(), w.week())
        };
        let today = Zoned::now().date();
        assert_eq!(iso_week_for_offset(0), iso(today));
        assert_eq!(
            iso_week_for_offset(-1),
            iso(today.checked_sub(7.days()).unwrap())
        );
    }

    #[test]
    fn the_current_week_sends_no_week_param_so_the_server_picks_it() {
        assert_eq!(week_param(0), None);
        assert_eq!(week_param(-2), Some(iso_week_for_offset(-2)));
    }

    #[test]
    fn a_row_label_pads_to_its_column_and_truncates_with_an_ellipsis() {
        assert_eq!(pad_or_truncate("ddia", 6, &piped()), "ddia  ");
        assert_eq!(pad_or_truncate("designing", 6, &piped()), "desig…");
        assert_eq!(pad_or_truncate("design", 6, &piped()), "design");
    }

    #[test]
    fn a_cut_row_label_ends_in_the_ellipsis_of_the_chosen_form() {
        for palette in [piped(), coloured()] {
            assert!(pad_or_truncate("designing", 6, &palette).ends_with(palette.ellipsis()));
        }
    }
}
