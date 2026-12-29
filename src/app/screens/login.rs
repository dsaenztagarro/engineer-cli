use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;

use crate::api::ApiClient;
use crate::app::action::Action;
use crate::app::footer::Keys;
use crate::ui::blocking::{render_blocking, Blocking, Recovery};
use crate::ui::theme::Palette;
use cli_ui::Level;
use cli_ui::Styles;
use cli_ui::{bordered, Focus};

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Pending,
    ServerError(String),
    Expired,
}

#[derive(Default)]
pub struct Login {
    state: State,
}

impl Login {
    pub fn on_enter(&mut self, _api: &ApiClient, _tx: &UnboundedSender<Action>) {}

    pub fn set_pending(&mut self) {
        self.state = State::Pending;
    }

    pub fn set_idle(&mut self) {
        self.state = State::Idle;
    }

    pub fn set_server_error(&mut self, reason: impl Into<String>) {
        self.state = State::ServerError(reason.into());
    }

    pub fn set_expired(&mut self) {
        self.state = State::Expired;
    }

    pub fn intercept_key(&mut self, key: KeyEvent) -> Option<Action> {
        match key.code {
            KeyCode::Enter | KeyCode::Char('l') => Some(Action::Login),
            _ => None,
        }
    }

    pub async fn handle(
        &mut self,
        _action: Action,
        _api: &ApiClient,
        _tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        match &self.state {
            State::ServerError(reason) => {
                render_blocking(
                    frame,
                    area,
                    &Blocking {
                        title: "Sign in".into(),
                        headline: "can't reach the identity server".into(),
                        detail: vec![
                            reason.clone(),
                            "the sign-in flow can't start — nothing was changed.".into(),
                        ],
                        recovery: Recovery::Retry,
                        footnote: None,
                    },
                    palette,
                );
                return;
            }
            State::Expired => {
                render_blocking(
                    frame,
                    area,
                    &Blocking {
                        title: "Sign in".into(),
                        headline: "session expired".into(),
                        detail: vec!["your session is no longer valid — sign in again.".into()],
                        recovery: Recovery::ReAuth,
                        footnote: None,
                    },
                    palette,
                );
                return;
            }
            State::Idle | State::Pending => {}
        }

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(7),
                Constraint::Min(0),
            ])
            .split(area);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(48),
                Constraint::Min(0),
            ])
            .split(rows[1]);

        let body = if matches!(self.state, State::Pending) {
            vec![
                Line::from(""),
                Line::from(Span::styled("Waiting for the browser…", palette.emphasis()))
                    .alignment(Alignment::Center),
                Line::from(Span::styled(
                    "Complete the login in your browser, then return here.",
                    palette.muted(),
                ))
                .alignment(Alignment::Center),
            ]
        } else {
            vec![
                Line::from(""),
                Line::from("You're not signed in.").alignment(Alignment::Center),
                Line::from("").alignment(Alignment::Center),
                Line::from(vec![
                    Span::raw("Press "),
                    Span::styled("Enter", palette.emphasis()),
                    Span::raw(" to log in."),
                ])
                .alignment(Alignment::Center),
            ]
        };

        frame.render_widget(
            Paragraph::new(body)
                .alignment(Alignment::Center)
                .block(bordered("Sign in", Focus::Idle, palette)),
            cols[1],
        );
    }

    /// Every state in which a field, a picker or a prompt owns the keyboard.
    #[cfg(test)]
    pub(crate) fn owned_states() -> Vec<Self> {
        [
            State::Idle,
            State::Pending,
            State::ServerError("down".into()),
            State::Expired,
        ]
        .into_iter()
        .map(|state| Login { state })
        .collect()
    }

    pub fn keys(&self) -> Keys {
        let keys = Keys::owned();
        let keys = match self.state {
            State::Pending => keys,
            State::ServerError(_) => keys.act("enter", "retry"),
            State::Expired => keys.act("enter", "sign in"),
            State::Idle => keys.act("enter", "log in"),
        };
        keys.quits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::marks::Severity;
    use crate::ui::theme::tests::on_screen;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render(l: &mut Login) -> String {
        let palette = &crate::ui::theme::tests::coloured();
        let mut t = Terminal::new(TestBackend::new(80, 20)).unwrap();
        t.draw(|f| l.render(f, f.area(), palette)).unwrap();
        t.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn idle_is_the_plain_sign_in_prompt() {
        let mut l = Login::default();
        let text = render(&mut l);
        assert!(text.contains("You're not signed in."), "{text}");
        assert!(
            !text.contains(on_screen(Severity::Error.mark())),
            "no blocking bar when idle: {text}"
        );
    }

    #[test]
    fn a_server_error_renders_the_tier3_blocking_screen() {
        let mut l = Login::default();
        l.set_server_error("identity.dev → HTTP 500");
        let text = render(&mut l);
        assert!(
            text.contains(&format!(
                "{} can't reach the identity server",
                on_screen(Severity::Error.mark())
            )),
            "loud blocking headline: {text}"
        );
        assert!(text.contains("HTTP 500"), "names the cause: {text}");
        assert!(text.contains("retry"), "offers retry: {text}");
    }

    #[test]
    fn an_expired_session_asks_to_sign_in_again() {
        let mut l = Login::default();
        l.set_expired();
        let text = render(&mut l);
        assert!(text.contains("session expired"), "{text}");
        assert!(text.contains("sign in"), "re-auth recovery: {text}");
    }
}
