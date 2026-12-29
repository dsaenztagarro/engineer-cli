//! Translates raw crossterm events into reducer `Action`s — the neovim-flavoured keymap.

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::app::action::{Action, BooksFilter};
use crate::app::screens::{Screen, ScreenKind};
use crate::app::App;

const HELP: &str = "help: j/k move · gg/G top/bottom · g t/g T next/previous view · g c timer · g p/r goto · / search · : command · <Space> leader · q quit";

pub fn translate(app: &mut App, ev: Event) -> Option<Action> {
    let Event::Key(key) = ev else { return None };
    if key.kind != KeyEventKind::Press {
        return None;
    }

    if app.command_buffer.is_some() {
        return command_mode(app, key);
    }

    if let Some(cap) = app.capture.as_ref() {
        return cap.translate(key);
    }

    if let Some(prefix) = app.pending.take() {
        return prefix.complete(key, &app.current);
    }

    if let Some(action) = app.current.intercept_key(key) {
        return Some(action);
    }

    if app.notification.is_some() && matches!(key.code, KeyCode::Esc) {
        return Some(Action::DismissNotification);
    }

    let keys = app.current.keys();
    if keys.owns_the_keyboard() {
        return keys.unclaimed(key);
    }
    if let Some(prefix) = keys.begins(key) {
        app.pending = Some(prefix);
        return None;
    }

    match (key.code, key.modifiers) {
        (KeyCode::Char(':'), _) => {
            app.command_buffer = Some(String::new());
            Some(Action::CommandBegin)
        }
        (KeyCode::Char('q'), KeyModifiers::NONE) => {
            if app.current.kind() == ScreenKind::Queue {
                Some(Action::Goto(ScreenKind::Home))
            } else {
                Some(Action::Quit)
            }
        }
        (KeyCode::Char('?'), _) => Some(Action::Notify {
            level: cli_ui::Level::Info,
            text: HELP.into(),
        }),
        (KeyCode::Char('r'), KeyModifiers::NONE) => Some(refresh_for(app.current.kind())),
        _ => screen_key(app, key),
    }
}

fn screen_key(app: &mut App, key: crossterm::event::KeyEvent) -> Option<Action> {
    use ScreenKind::*;
    match app.current.kind() {
        Login => None,
        Home => match key.code {
            KeyCode::Char('t') => Some(Action::Goto(Timer)),
            KeyCode::Char('a') => Some(Action::Goto(ActivityNew)),
            KeyCode::Char('A') => Some(Action::Goto(Activities)),
            KeyCode::Char('R') => Some(Action::Goto(Review)),
            KeyCode::Char('b') => Some(Action::Goto(Books)),
            KeyCode::Char('p') => Some(Action::Goto(Progress)),
            KeyCode::Char('n') => Some(Action::Goto(Notes)),
            KeyCode::Char('i') => Some(Action::Goto(Inbox)),
            KeyCode::Char('c') => Some(Action::CaptureOpen),
            _ => None,
        },
        Books => books_key(key),
        BookDetail => book_detail_key(key),
        ActivityNew => activity_normal_key(key),
        Activities => activities_key(key),
        Progress => progress_key(key),
        Week => week_key(key),
        Timer => timer_key(key),
        Notes => notes_key(key),
        Review => review_key(app, key),
        Inbox => inbox_key(app, key),
        Connect => connect_key(key),
        Queue => queue_key(key),
        Settings => match key.code {
            KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(Home)),
            _ => None,
        },
        Audit => audit_key(key),
    }
}

fn inbox_key(app: &App, key: crossterm::event::KeyEvent) -> Option<Action> {
    use crate::app::screens::inbox::Stage;
    let Screen::Inbox(s) = &app.current else {
        return None;
    };
    match s.stage() {
        Stage::List => match key.code {
            KeyCode::Char('j') | KeyCode::Down => Some(Action::InboxMove(1)),
            KeyCode::Char('k') | KeyCode::Up => Some(Action::InboxMove(-1)),
            KeyCode::Enter | KeyCode::Char('l') => Some(Action::InboxOpen),
            KeyCode::Char('x') => Some(Action::InboxRejectBegin),
            KeyCode::Char('a') => Some(Action::InboxAck),
            KeyCode::Char('c') => Some(Action::Goto(ScreenKind::Connect)),
            KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(ScreenKind::Home)),
            _ => None,
        },
        Stage::Draft => match key.code {
            KeyCode::Enter => Some(Action::InboxAccept),
            KeyCode::Char('J') | KeyCode::Char('j') | KeyCode::Down => {
                Some(Action::InboxDraftStep(1))
            }
            KeyCode::Char('K') | KeyCode::Char('k') | KeyCode::Up => {
                Some(Action::InboxDraftStep(-1))
            }
            KeyCode::Char('x') => Some(Action::InboxRejectBegin),
            KeyCode::Char('a') => Some(Action::InboxAck),
            KeyCode::Char('h') | KeyCode::Esc => Some(Action::InboxCloseDetail),
            _ => None,
        },
    }
}

fn connect_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => Some(Action::ConnectMove(1)),
        KeyCode::Char('k') | KeyCode::Up => Some(Action::ConnectMove(-1)),
        KeyCode::Char('c') => Some(Action::ConnectBegin),
        KeyCode::Char('d') => Some(Action::ConnectDisconnectBegin),
        KeyCode::Char('s') => Some(Action::ConnectSync),
        KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(ScreenKind::Inbox)),
        _ => None,
    }
}

fn queue_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => Some(Action::QueueSelectMove(1)),
        KeyCode::Char('k') | KeyCode::Up => Some(Action::QueueSelectMove(-1)),
        KeyCode::Char('x') => Some(Action::QueueDropSelected),
        KeyCode::Enter | KeyCode::Char('l') => Some(Action::QueueOpenReconcile),
        KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(ScreenKind::Home)),
        _ => None,
    }
}

fn audit_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => Some(Action::AuditMove(1)),
        KeyCode::Char('k') | KeyCode::Up => Some(Action::AuditMove(-1)),
        KeyCode::Char('a') => Some(Action::AuditAcknowledge),
        KeyCode::Char('t') => Some(Action::AuditTrim),
        KeyCode::Char('d') => Some(Action::AuditDelete),
        KeyCode::Char('f') => Some(Action::AuditFix),
        KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(ScreenKind::Progress)),
        _ => None,
    }
}

fn review_key(app: &App, key: crossterm::event::KeyEvent) -> Option<Action> {
    use crate::app::screens::review::Stage;
    let Screen::Review(s) = &app.current else {
        return None;
    };
    match s.stage() {
        Stage::Dashboard => match key.code {
            KeyCode::Enter | KeyCode::Char('s') => Some(Action::ReviewStartSitting),
            KeyCode::Char('b') => Some(Action::ReviewOpenBrowse),
            KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(ScreenKind::Home)),
            _ => None,
        },
        Stage::Browse => match (key.code, key.modifiers) {
            (KeyCode::Char('j'), _) | (KeyCode::Down, _) => Some(Action::ReviewBrowseMove(1)),
            (KeyCode::Char('k'), _) | (KeyCode::Up, _) => Some(Action::ReviewBrowseMove(-1)),
            (KeyCode::Char('G'), _) => Some(Action::ReviewBrowseJumpEnd),
            (KeyCode::Enter, _) | (KeyCode::Char('l'), _) => Some(Action::ReviewBrowseOpenDetail),
            (KeyCode::Char('s'), _) => Some(Action::ReviewBrowseCycleSort),
            (KeyCode::Char(']'), _) => Some(Action::ReviewBrowsePageNext),
            (KeyCode::Char('['), _) => Some(Action::ReviewBrowsePagePrev),
            (KeyCode::Char('h'), _) | (KeyCode::Esc, _) => Some(Action::ReviewOpenDashboard),
            _ => None,
        },
        // The sitting's keys are the screen's `intercept_key`.
        Stage::Sitting => None,
    }
}

fn activities_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match (key.code, key.modifiers) {
        (KeyCode::Char('j'), _) | (KeyCode::Down, _) => Some(Action::ActivitiesMove(1)),
        (KeyCode::Char('k'), _) | (KeyCode::Up, _) => Some(Action::ActivitiesMove(-1)),
        (KeyCode::Char('G'), _) => Some(Action::ActivitiesJumpEnd),
        (KeyCode::Enter, _) | (KeyCode::Char('l'), _) => Some(Action::ActivitiesOpenDetail),
        (KeyCode::Char('c'), _) => Some(Action::ActivitiesComplete),
        (KeyCode::Char('a'), _) => Some(Action::ActivitiesArchive),
        (KeyCode::Char('d'), _) => Some(Action::ActivitiesDuplicate),
        (KeyCode::Char('t'), _) => Some(Action::ActivitiesStartTimer),
        (KeyCode::Char('f'), _) => Some(Action::ActivitiesCycleFilter),
        (KeyCode::Char(']'), _) => Some(Action::ActivitiesPageNext),
        (KeyCode::Char('['), _) => Some(Action::ActivitiesPagePrev),
        (KeyCode::Char('h'), _) => Some(Action::Goto(ScreenKind::Home)),
        _ => None,
    }
}

fn notes_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match (key.code, key.modifiers) {
        (KeyCode::Char('j'), _) | (KeyCode::Down, _) => Some(Action::NotesMove(1)),
        (KeyCode::Char('k'), _) | (KeyCode::Up, _) => Some(Action::NotesMove(-1)),
        (KeyCode::Char('G'), _) => Some(Action::NotesJumpEnd),
        (KeyCode::Enter, _) | (KeyCode::Char('l'), _) => Some(Action::NotesOpenDetail),
        (KeyCode::Char('a'), _) => Some(Action::NotesArchiveSelected),
        (KeyCode::Char('e'), _) => Some(Action::NotesEditSelected),
        (KeyCode::Char('t'), _) => Some(Action::NotesToggleArchived),
        (KeyCode::Char('c'), _) => Some(Action::CaptureOpen),
        (KeyCode::Char('h'), _) => Some(Action::Goto(ScreenKind::Home)),
        _ => None,
    }
}

/// Stage-agnostic: the screen's reducer validates each intent against its stage.
fn timer_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Char('s') => Some(Action::TimerSave),
        KeyCode::Char('p') => Some(Action::TimerPauseResume),
        // A legacy alias of `s`, kept for muscle memory.
        KeyCode::Char('x') => Some(Action::TimerStop),
        KeyCode::Char('d') => Some(Action::TimerDiscard),
        KeyCode::Char('i') => Some(Action::TimerToggleRail),
        KeyCode::Char('m') => Some(Action::TimerModeSwitch),
        KeyCode::Char('n') => Some(Action::TimerSkipInterval),
        KeyCode::Char('/') => Some(Action::TimerBindBegin),
        KeyCode::Char('b') => Some(Action::TimerBreak),
        KeyCode::Char('u') => Some(Action::TimerUndo),
        KeyCode::Enter => Some(Action::TimerDismissStopped),
        KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(ScreenKind::Home)),
        _ => None,
    }
}

fn progress_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match (key.code, key.modifiers) {
        (KeyCode::Char('a'), _) => Some(Action::Goto(ScreenKind::Audit)),
        (KeyCode::Char('j'), _) | (KeyCode::Down, _) => Some(Action::ProgressSelectMove(1)),
        (KeyCode::Char('k'), _) | (KeyCode::Up, _) => Some(Action::ProgressSelectMove(-1)),
        (KeyCode::Char('e'), _) => Some(Action::ProgressAdjustBegin),
        (KeyCode::Char('x'), _) => Some(Action::ProgressRetire),
        (KeyCode::Char('n'), _) => Some(Action::ProgressDeclareBegin),
        (KeyCode::Char('['), _) => Some(Action::ProgressWeekStep(-1)),
        (KeyCode::Char(']'), _) => Some(Action::ProgressWeekStep(1)),
        (KeyCode::Char('t'), _) => Some(Action::ProgressWeekReset),
        // Not `g`: that is the global goto prefix.
        (KeyCode::Tab, _) => Some(Action::ProgressFoldCycle),
        (KeyCode::Char('h'), _) | (KeyCode::Esc, _) => Some(Action::Goto(ScreenKind::Home)),
        _ => None,
    }
}

fn week_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match (key.code, key.modifiers) {
        (KeyCode::Char('j'), _) | (KeyCode::Down, _) => Some(Action::WeekSelectMove(1)),
        (KeyCode::Char('k'), _) | (KeyCode::Up, _) => Some(Action::WeekSelectMove(-1)),
        (KeyCode::Char('s'), _) => Some(Action::WeekStartTimer),
        (KeyCode::Char('a'), _) => Some(Action::WeekAddBegin),
        (KeyCode::Char('e'), _) => Some(Action::WeekAdjustBegin),
        (KeyCode::Char('d'), _) => Some(Action::WeekDrop),
        // `r` is the global refresh, so reflect is `i`.
        (KeyCode::Char('i'), _) => Some(Action::WeekReflect),
        (KeyCode::Char('['), _) => Some(Action::WeekStep(-1)),
        (KeyCode::Char(']'), _) => Some(Action::WeekStep(1)),
        (KeyCode::Char('t'), _) => Some(Action::WeekReset),
        (KeyCode::Char('h'), _) | (KeyCode::Esc, _) => Some(Action::Goto(ScreenKind::Home)),
        _ => None,
    }
}

fn books_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match (key.code, key.modifiers) {
        (KeyCode::Char('j'), _) | (KeyCode::Down, _) => Some(Action::BooksMove(1)),
        (KeyCode::Char('k'), _) | (KeyCode::Up, _) => Some(Action::BooksMove(-1)),
        (KeyCode::Char('d'), KeyModifiers::CONTROL) => Some(Action::BooksMove(10)),
        (KeyCode::Char('u'), KeyModifiers::CONTROL) => Some(Action::BooksMove(-10)),
        (KeyCode::Char('G'), _) => Some(Action::BooksJumpEnd),
        (KeyCode::Enter, _) | (KeyCode::Char('l'), _) => Some(Action::BooksOpen),
        (KeyCode::Char('h'), _) => Some(Action::Goto(ScreenKind::Home)),
        (KeyCode::Char('1'), _) => Some(Action::BooksFilter(BooksFilter::All)),
        (KeyCode::Char('2'), _) => Some(Action::BooksFilter(BooksFilter::Reading)),
        (KeyCode::Char('3'), _) => Some(Action::BooksFilter(BooksFilter::Completed)),
        _ => None,
    }
}

fn book_detail_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => Some(Action::ChapterMove(1)),
        KeyCode::Char('k') | KeyCode::Up => Some(Action::ChapterMove(-1)),
        KeyCode::Char(' ') => Some(Action::ToggleChapterDone),
        KeyCode::Char('p') => Some(Action::BeginEditPage),
        KeyCode::Char('s') => Some(Action::BookStatusPicker),
        KeyCode::Char('h') | KeyCode::Esc => Some(Action::Goto(ScreenKind::Books)),
        _ => None,
    }
}

fn activity_normal_key(key: crossterm::event::KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => Some(Action::ActivityFieldNext),
        KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => Some(Action::ActivityFieldPrev),
        KeyCode::Char('i') | KeyCode::Enter => Some(Action::ActivityEnterInsert),
        KeyCode::Esc => Some(Action::Goto(ScreenKind::Home)),
        _ => None,
    }
}

fn command_mode(app: &mut App, key: crossterm::event::KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Esc => {
            app.command_buffer = None;
            Some(Action::CommandCancel)
        }
        KeyCode::Enter => Some(Action::CommandSubmit),
        KeyCode::Tab => {
            if let Some(b) = app.command_buffer.as_mut() {
                *b = crate::app::command::complete(b);
            }
            Some(Action::CommandInput)
        }
        KeyCode::Backspace => {
            if let Some(b) = app.command_buffer.as_mut() {
                b.pop();
            }
            Some(Action::CommandBackspace)
        }
        KeyCode::Char(c) => {
            if let Some(b) = app.command_buffer.as_mut() {
                b.push(c);
            }
            Some(Action::CommandInput)
        }
        _ => None,
    }
}

fn refresh_for(kind: ScreenKind) -> Action {
    match kind {
        ScreenKind::Progress => Action::RefreshProgress,
        ScreenKind::Week => Action::RefreshWeek,
        ScreenKind::Timer => Action::TimerReload,
        ScreenKind::Notes => Action::RefreshNotes,
        ScreenKind::Activities => Action::RefreshActivities,
        ScreenKind::Review => Action::RefreshReview,
        ScreenKind::Inbox => Action::RefreshInbox,
        ScreenKind::Connect => Action::RefreshConnect,
        ScreenKind::Settings => Action::SettingsReload,
        ScreenKind::Audit => Action::AuditReload,
        ScreenKind::Queue => Action::QueueRetry,
        _ => Action::RefreshHome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::footer::Prefix;
    use cli_ui::{Level, Notification};
    use crossterm::event::KeyEvent;

    fn app_on(kind: ScreenKind) -> App {
        let (mut app, rx) = crate::app::tests::test_app(None);
        Box::leak(Box::new(rx));
        app.current = Screen::new(kind);
        app
    }

    fn press(app: &mut App, code: KeyCode) -> Option<Action> {
        translate(app, Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    #[test]
    fn q_quits_everywhere_but_the_queue_inspector_where_it_steps_home() {
        let mut home = app_on(ScreenKind::Home);
        assert!(matches!(
            press(&mut home, KeyCode::Char('q')),
            Some(Action::Quit)
        ));
        let mut queue = app_on(ScreenKind::Queue);
        assert!(matches!(
            press(&mut queue, KeyCode::Char('q')),
            Some(Action::Goto(ScreenKind::Home))
        ));
    }

    #[test]
    fn esc_dismisses_a_notification_before_the_screen_sees_it() {
        let mut app = app_on(ScreenKind::Books);
        app.show(Notification::new(Level::Info, "saved"));
        assert!(matches!(
            press(&mut app, KeyCode::Esc),
            Some(Action::DismissNotification)
        ));
    }

    #[test]
    fn the_capture_overlay_owns_every_key_while_open() {
        let mut app = app_on(ScreenKind::Home);
        app.capture = Some(crate::app::capture::QuickCapture::new());
        assert!(!matches!(
            press(&mut app, KeyCode::Char('q')),
            Some(Action::Quit)
        ));
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(
            app.pending, None,
            "the global prefix never arms under the overlay"
        );
    }

    #[test]
    fn r_on_the_queue_inspector_retries_now_instead_of_rereading() {
        assert!(matches!(refresh_for(ScreenKind::Queue), Action::QueueRetry));
        assert!(matches!(refresh_for(ScreenKind::Home), Action::RefreshHome));
    }

    /// `g`, then `second`, on a screen of `kind`.
    fn go_to(kind: ScreenKind, second: char) -> Option<Action> {
        let mut app = app_on(kind);
        assert!(press(&mut app, KeyCode::Char('g')).is_none());
        assert_eq!(app.pending, Some(Prefix::GoTo));
        let done = press(&mut app, KeyCode::Char(second));
        assert_eq!(app.pending, None, "a second key ends the prefix");
        done
    }

    fn lands(action: Option<Action>) -> Option<ScreenKind> {
        match action {
            Some(Action::Goto(kind)) => Some(kind),
            _ => None,
        }
    }

    #[test]
    fn g_t_moves_to_the_next_view_and_wraps_after_the_last() {
        assert_eq!(lands(go_to(ScreenKind::Home, 't')), Some(ScreenKind::Timer));
        assert_eq!(lands(go_to(ScreenKind::Timer, 't')), Some(ScreenKind::Week));
        assert_eq!(
            lands(go_to(ScreenKind::Activities, 't')),
            Some(ScreenKind::Home)
        );
        assert_eq!(
            lands(go_to(ScreenKind::BookDetail, 't')),
            Some(ScreenKind::Notes),
            "a screen inside a view moves from its parent"
        );
    }

    #[test]
    fn g_capital_t_moves_to_the_previous_view_and_wraps_before_the_first() {
        assert_eq!(
            lands(go_to(ScreenKind::Home, 'T')),
            Some(ScreenKind::Activities)
        );
        assert_eq!(lands(go_to(ScreenKind::Week, 'T')), Some(ScreenKind::Timer));
        assert_eq!(
            lands(go_to(ScreenKind::Settings, 'T')),
            Some(ScreenKind::Home)
        );
    }

    #[test]
    fn g_c_goes_to_the_timer() {
        assert_eq!(
            lands(go_to(ScreenKind::Books, 'c')),
            Some(ScreenKind::Timer)
        );
    }

    #[test]
    fn g_g_still_tops_a_list() {
        assert!(matches!(
            go_to(ScreenKind::Books, 'g'),
            Some(Action::BooksJumpStart)
        ));
        assert!(matches!(
            go_to(ScreenKind::Notes, 'g'),
            Some(Action::NotesJumpStart)
        ));
        assert!(go_to(ScreenKind::Home, 'g').is_none(), "inert with no list");
    }

    #[test]
    fn space_waits_for_the_leaders_second_key() {
        let mut app = app_on(ScreenKind::Home);
        assert!(press(&mut app, KeyCode::Char(' ')).is_none());
        assert_eq!(app.pending, Some(Prefix::Leader));
        assert!(matches!(
            press(&mut app, KeyCode::Char('t')),
            Some(Action::Goto(ScreenKind::Timer))
        ));
        assert_eq!(app.pending, None);
    }

    #[test]
    fn esc_cancels_a_waiting_prefix_without_acting() {
        let mut app = app_on(ScreenKind::Home);
        press(&mut app, KeyCode::Char('g'));
        assert!(press(&mut app, KeyCode::Esc).is_none());
        assert_eq!(app.pending, None);
    }

    #[tokio::test]
    async fn a_field_picker_or_prompt_begins_no_prefix() {
        let mut app = app_on(ScreenKind::BookDetail);
        app.handle(Action::BeginEditPage).await;
        assert!(!app.current.keys().text().contains("go to"));
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.pending, None, "g is not a prefix at the prompt");
        assert!(
            !matches!(
                press(&mut app, KeyCode::Char('h')),
                Some(Action::Goto(ScreenKind::Home))
            ),
            "g then h does not leave the prompt"
        );
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.pending, None, "space is not the leader at the prompt");
    }

    #[tokio::test]
    async fn a_waiting_prefix_takes_the_next_key_before_the_screen_does() {
        let mut app = app_on(ScreenKind::Timer);
        app.handle(Action::TimerLoaded(Box::new(
            serde_json::from_value(serde_json::json!({
                "running": true, "bound": true, "paused": false,
                "label": "consensus", "elapsed_seconds": 60,
            }))
            .unwrap(),
        )))
        .await;
        assert!(matches!(
            press(&mut app, KeyCode::Char(' ')),
            Some(Action::TimerPauseResume)
        ));
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.pending, Some(Prefix::GoTo));
        assert!(
            press(&mut app, KeyCode::Char(' ')).is_none(),
            "space completes nothing after g, so it does not pause"
        );
        assert_eq!(app.pending, None, "and the prefix is dropped");
    }

    #[test]
    fn a_waiting_prefix_takes_esc_before_a_notification_does() {
        let mut app = app_on(ScreenKind::Books);
        press(&mut app, KeyCode::Char('g'));
        app.show(Notification::new(Level::Info, "saved"));
        assert!(press(&mut app, KeyCode::Esc).is_none(), "esc cancels g");
        assert_eq!(app.pending, None);
        assert!(app.notification.is_some(), "the notification stays");
        assert!(matches!(
            press(&mut app, KeyCode::Esc),
            Some(Action::DismissNotification)
        ));
    }

    #[test]
    fn a_key_that_completes_nothing_drops_the_prefix_and_does_nothing_else() {
        let mut app = app_on(ScreenKind::Home);
        press(&mut app, KeyCode::Char('g'));
        assert!(
            press(&mut app, KeyCode::Char('q')).is_some(),
            "q completes g"
        );
        press(&mut app, KeyCode::Char(' '));
        assert!(
            press(&mut app, KeyCode::Char('?')).is_none(),
            "? is not a completion of the leader, so it shows no help"
        );
        assert_eq!(app.pending, None);
    }

    #[test]
    fn help_answers_where_the_footer_offers_it() {
        let mut home = app_on(ScreenKind::Home);
        assert!(home.current.keys().text().contains("<?> help"));
        assert!(matches!(
            press(&mut home, KeyCode::Char('?')),
            Some(Action::Notify { .. })
        ));
        let mut login = app_on(ScreenKind::Login);
        assert!(!login.current.keys().text().contains("help"));
        assert!(press(&mut login, KeyCode::Char('?')).is_none());
    }

    #[test]
    fn the_help_line_names_the_view_keys_and_the_timers_go_to() {
        let mut app = app_on(ScreenKind::Home);
        let Some(Action::Notify { text, .. }) = press(&mut app, KeyCode::Char('?')) else {
            panic!("? shows the help line");
        };
        assert!(text.contains("g t/g T next/previous view"), "{text}");
        assert!(text.contains("g c timer"), "{text}");
    }

    /// A book's page with its chapters loaded, so its status picker opens.
    async fn a_books_page() -> App {
        let mut app = app_on(ScreenKind::BookDetail);
        let book = serde_json::from_value(serde_json::json!({
            "id": 7, "title": "SICP", "status": "reading"
        }))
        .unwrap();
        app.handle(Action::BookDetailLoaded {
            book: Box::new(book),
            chapters: vec![],
        })
        .await;
        app
    }

    /// `key` pressed on `app`: what it sends, and that the state is as it was.
    fn ignored(app: &mut App, key: KeyCode) {
        let before = app.current.keys();
        let sent = press(app, key);
        assert!(sent.is_none(), "{key:?} sent {sent:?}");
        assert_eq!(app.current.keys(), before, "the state is unchanged");
        assert_eq!(app.pending, None);
        assert_eq!(app.command_buffer, None);
    }

    #[tokio::test]
    async fn space_at_the_page_prompt_sends_no_chapter_and_leaves_the_prompt_open() {
        let mut app = a_books_page().await;
        app.handle(Action::BeginEditPage).await;
        app.handle(Action::EditPageInput('4')).await;
        ignored(&mut app, KeyCode::Char(' '));
        assert!(app.current.keys().text().contains("<0-9> page"));
    }

    #[tokio::test]
    async fn space_in_the_status_picker_sends_no_chapter_and_leaves_the_picker_open() {
        let mut app = a_books_page().await;
        app.handle(Action::BookStatusPicker).await;
        assert!(
            app.current.keys().text().contains("pick"),
            "the picker is open"
        );
        ignored(&mut app, KeyCode::Char(' '));
        assert!(app.current.keys().text().contains("pick"));
    }

    /// Every key a person can press: each printable character, the named keys
    /// and the control chords a list binds.
    fn every_key() -> Vec<KeyEvent> {
        let named = [
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Backspace,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
        ];
        let plain = (' '..='~').map(KeyCode::Char).chain(named);
        let plain = plain.map(|code| KeyEvent::new(code, KeyModifiers::NONE));
        let chords = ['c', 'd', 'u', 'n', 'p']
            .map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        plain.chain(chords).collect()
    }

    #[test]
    fn a_field_picker_or_prompt_owns_the_keyboard_so_a_key_it_does_not_take_does_nothing() {
        for kind in ScreenKind::ALL {
            for at in 0..Screen::owned_states(kind).len() {
                let state = || Screen::owned_states(kind).remove(at);
                let keys = state().keys();
                assert!(keys.owns_the_keyboard(), "{kind:?} state {at} is at rest");
                for key in every_key() {
                    if state().intercept_key(key).is_some() {
                        continue;
                    }
                    let mut app = app_on(kind);
                    app.current = state();
                    let sent = translate(&mut app, Event::Key(key));
                    assert_eq!(app.pending, None, "{kind:?} state {at}: {key:?}");
                    match sent {
                        None => {}
                        Some(Action::Quit) if key.code == KeyCode::Char('q') => {
                            assert!(keys.text().contains("<q> quit"), "{kind:?} state {at}")
                        }
                        Some(action) => {
                            panic!("{kind:?} state {at}: {key:?} reached the screen: {action:?}")
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_sign_in_screen_logs_in_with_enter_and_quits_with_q() {
        let mut app = app_on(ScreenKind::Login);
        assert!(matches!(
            press(&mut app, KeyCode::Enter),
            Some(Action::Login)
        ));
        assert!(matches!(
            press(&mut app, KeyCode::Char('q')),
            Some(Action::Quit)
        ));
    }

    #[test]
    fn a_notes_detail_edits_with_e_and_archives_with_a_as_its_footer_offers() {
        let mut app = app_on(ScreenKind::Notes);
        app.current = Screen::owned_states(ScreenKind::Notes).remove(0);
        let offered = app.current.keys().text();
        assert!(offered.contains("<e> edit") && offered.contains("<a> archive"));
        assert!(matches!(
            press(&mut app, KeyCode::Char('e')),
            Some(Action::NotesEditSelected)
        ));
        assert!(matches!(
            press(&mut app, KeyCode::Char('a')),
            Some(Action::NotesArchiveSelected)
        ));
    }

    /// How far an action moves a list, for the actions that move one.
    fn moves(action: &Action) -> Option<i32> {
        match action {
            Action::ActivitiesMove(n)
            | Action::NotesMove(n)
            | Action::BooksMove(n)
            | Action::ReviewBrowseMove(n) => Some(*n),
            _ => None,
        }
    }

    #[test]
    fn up_and_down_move_the_narrowed_list_while_a_search_is_typed() {
        use crate::app::footer::Keys;
        let mut searched = Vec::new();
        for kind in ScreenKind::ALL {
            for at in 0..Screen::owned_states(kind).len() {
                let state = || Screen::owned_states(kind).remove(at);
                if state().keys() != Keys::search() {
                    continue;
                }
                searched.push(kind);
                assert!(state().keys().text().contains("<up/down> move"), "{kind:?}");
                for (code, step) in [(KeyCode::Down, 1), (KeyCode::Up, -1)] {
                    let mut app = app_on(kind);
                    app.current = state();
                    let sent = press(&mut app, code);
                    assert_eq!(
                        sent.as_ref().and_then(moves),
                        Some(step),
                        "{kind:?}: {sent:?}"
                    );
                }
            }
        }
        assert_eq!(
            searched,
            [
                ScreenKind::Books,
                ScreenKind::Activities,
                ScreenKind::Notes,
                ScreenKind::Review
            ]
        );
    }

    #[test]
    fn q_quits_a_state_that_owns_the_keyboard_and_says_so_unless_the_state_takes_q_itself() {
        let q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        for kind in ScreenKind::ALL {
            for at in 0..Screen::owned_states(kind).len() {
                let takes_q = Screen::owned_states(kind)
                    .remove(at)
                    .intercept_key(q)
                    .is_some();
                let mut app = app_on(kind);
                app.current = Screen::owned_states(kind).remove(at);
                let offered = app.current.keys().text().contains("<q> quit");
                let quits = matches!(translate(&mut app, Event::Key(q)), Some(Action::Quit));
                assert_eq!(quits, !takes_q, "{kind:?} state {at}");
                assert_eq!(offered, quits, "{kind:?} state {at}");
            }
        }
    }
}
