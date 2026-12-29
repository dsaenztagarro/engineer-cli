//! Every status, level and work-state mark the screens and the headless verbs
//! draw, each decided in one place: the glyph decision it is and the ink it
//! takes. The form a mark is drawn in is the palette's, never this module's.

use ratatui::style::Color;
use ratatui::text::Span;

use super::theme::{paint, Glyph, Ink, Palette};
use super::tokens as t;
use crate::api::Timer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub glyph: Glyph,
    pub ink: Ink,
}

impl Mark {
    const fn new(glyph: Glyph, ink: Ink) -> Self {
        Mark { glyph, ink }
    }

    /// The mark in the palette's glyph form.
    pub fn text(self, palette: &Palette) -> &'static str {
        palette.glyph(self.glyph)
    }

    pub fn colour(self, palette: &Palette) -> Color {
        palette.ink(self.ink)
    }

    pub fn span(self, palette: &Palette) -> Span<'static> {
        Span::styled(self.text(palette), palette.style_of(self.ink))
    }

    /// `label` after the mark, the pair in the mark's ink.
    pub fn labelled(self, label: &str, palette: Palette) -> String {
        paint(
            &format!("{} {label}", self.text(&palette)),
            self.ink,
            palette,
        )
    }

    /// The mark as headless output paints it: its ink on a coloured terminal,
    /// plain otherwise.
    pub fn painted(self, palette: Palette) -> String {
        paint(self.text(&palette), self.ink, palette)
    }
}

/// What a timer is doing, as the screen's status cell, its watch face and
/// `engineer timer` each name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerState {
    None,
    Running,
    Idle,
    Paused,
    Break,
    Over,
    Work,
}

impl TimerState {
    pub fn of(timer: &Timer) -> Self {
        if !timer.running {
            return TimerState::None;
        }
        if timer.idle == Some(true) {
            return TimerState::Idle;
        }
        if timer.paused {
            return TimerState::Paused;
        }
        match (timer.mode.as_deref(), timer.phase.as_deref()) {
            (Some("focus"), Some("break")) => TimerState::Break,
            _ if timer.over => TimerState::Over,
            (Some("focus"), _) => TimerState::Work,
            _ => TimerState::Running,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            TimerState::None => "none",
            TimerState::Running => "running",
            TimerState::Idle => "idle",
            TimerState::Paused => "paused",
            TimerState::Break => "break",
            TimerState::Over => "over",
            TimerState::Work => "work",
        }
    }

    pub const fn mark(self) -> Mark {
        match self {
            TimerState::Running => Mark::new(t::GLYPH_STATUS_RUN, Ink::Success),
            TimerState::Paused => Mark::new(t::GLYPH_STATUS_PAUSE, Ink::Warn),
            TimerState::Idle => Mark::new(t::GLYPH_STATUS_IDLE_RUN, Ink::Warn),
            TimerState::Over => Mark::new(t::GLYPH_STATUS_RUN, Ink::Warn),
            TimerState::Work => Mark::new(t::GLYPH_STATUS_FOCUS, Ink::Accent),
            TimerState::Break | TimerState::None => Mark::new(t::GLYPH_STATUS_OFF, Ink::Muted),
        }
    }
}

/// The offline write queue's states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueState {
    /// A write held for the next reconnect.
    Queued,
    /// The count of writes waiting.
    Backlog,
    Diverged,
    Synced,
}

impl QueueState {
    /// `label` after the state's mark, the pair in the state's ink.
    pub fn labelled(self, label: &str, palette: Palette) -> String {
        self.mark().labelled(label, palette)
    }

    pub const fn mark(self) -> Mark {
        match self {
            QueueState::Queued => Mark::new(t::GLYPH_WORK_QUEUED, Ink::Warn),
            QueueState::Backlog => Mark::new(t::GLYPH_WORK_BACKLOG, Ink::Accent),
            QueueState::Diverged => WorkState::Dropped.mark(),
            QueueState::Synced => Severity::Success.mark(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceVerdict {
    OnPace,
    Behind,
}

impl PaceVerdict {
    pub const fn mark(self) -> Mark {
        match self {
            PaceVerdict::OnPace => Severity::Success.mark(),
            PaceVerdict::Behind => Severity::Warn.mark(),
        }
    }
}

/// The notification and blocking levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Success,
    Warn,
    Error,
}

impl Severity {
    pub const fn mark(self) -> Mark {
        match self {
            Severity::Success => Mark::new(t::GLYPH_LEVEL_SUCCESS, Ink::Success),
            Severity::Warn => Mark::new(t::GLYPH_LEVEL_WARN, Ink::Warn),
            Severity::Error => Mark::new(t::GLYPH_LEVEL_ERROR, Ink::Danger),
        }
    }
}

/// The client's own work-state marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkState {
    Ended,
    Bound,
    Dropped,
    StartBare,
    New,
    Keep,
    /// A count waiting, calm until it needs attention.
    WaitingCalm,
    WaitingUrgent,
}

impl WorkState {
    pub const fn mark(self) -> Mark {
        match self {
            WorkState::Ended => Mark::new(t::GLYPH_WORK_ENDED, Ink::Muted),
            WorkState::Bound => Mark::new(t::GLYPH_WORK_BOUND, Ink::Accent),
            WorkState::Dropped => Mark::new(t::GLYPH_WORK_DROPPED, Ink::Danger),
            WorkState::StartBare => Mark::new(t::GLYPH_WORK_START_BARE, Ink::Accent),
            WorkState::New => Mark::new(t::GLYPH_WORK_NEW, Ink::Accent),
            WorkState::Keep => Mark::new(t::GLYPH_WORK_KEEP, Ink::Accent),
            WorkState::WaitingCalm => Mark::new(t::GLYPH_WAITING_CALM, Ink::Muted),
            WorkState::WaitingUrgent => Mark::new(t::GLYPH_WAITING_URGENT, Ink::Warn),
        }
    }
}

/// What a headless verb did to the thing it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Done,
    Changed,
    Ended,
}

impl Act {
    pub const fn mark(self) -> Mark {
        match self {
            Act::Done => Mark::new(t::GLYPH_STATUS_RUN, Ink::Success),
            Act::Changed => Mark::new(t::GLYPH_STATUS_RUN, Ink::Accent),
            Act::Ended => WorkState::Ended.mark(),
        }
    }
}

/// A plan item's state on the Home and Week screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Done,
    Live,
    Todo,
}

impl ItemState {
    pub const fn mark(self) -> Mark {
        match self {
            ItemState::Done => Severity::Success.mark(),
            ItemState::Live => TimerState::Running.mark(),
            ItemState::Todo => TimerState::None.mark(),
        }
    }
}

/// An assisted-capture source's connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceState {
    Connected,
    NeedsAuth,
    Disconnected,
}

impl SourceState {
    pub const fn mark(self) -> Mark {
        match self {
            SourceState::Connected => TimerState::Running.mark(),
            SourceState::NeedsAuth => Severity::Warn.mark(),
            SourceState::Disconnected => TimerState::None.mark(),
        }
    }
}

/// The focus round's pips: one per interval banked, the one under way, and a
/// slot still open.
pub const PIP_DONE: Mark = Mark::new(t::GLYPH_STATUS_RUN, Ink::Success);
pub const PIP_NOW: Mark = Mark::new(t::GLYPH_STATUS_RUN, Ink::Accent);
pub const PIP_OPEN: Mark = Mark::new(t::GLYPH_STATUS_OFF, Ink::Muted);

/// The selected and the other option of a choice between two.
pub const CHOSEN: Mark = Mark::new(t::GLYPH_STATUS_RUN, Ink::Accent);
pub const UNCHOSEN: Mark = Mark::new(t::GLYPH_STATUS_OFF, Ink::Muted);

/// The pointer in front of the chosen row of a list. The token set has no
/// decision for it yet, so the one place it is spelled is here.
pub const CHOICE_POINTER: &str = "▌ ";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::{coloured, piped};

    fn timer(json: serde_json::Value) -> Timer {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_timer_states_mark_is_drawn_in_the_chosen_form() {
        for (state, glyph) in [
            (TimerState::Running, t::GLYPH_STATUS_RUN),
            (TimerState::Paused, t::GLYPH_STATUS_PAUSE),
            (TimerState::Idle, t::GLYPH_STATUS_IDLE_RUN),
            (TimerState::Work, t::GLYPH_STATUS_FOCUS),
            (TimerState::Break, t::GLYPH_STATUS_OFF),
        ] {
            assert_eq!(state.mark().text(&coloured()), glyph.nerd);
            assert_eq!(state.mark().text(&piped()), glyph.unicode);
        }
    }

    #[test]
    fn a_timer_state_is_read_from_the_timer_once_for_the_screen_and_the_verb() {
        let of = |json| TimerState::of(&timer(json));
        assert_eq!(of(serde_json::json!({"running": false})), TimerState::None);
        assert_eq!(
            of(serde_json::json!({"running": true, "paused": true, "idle": true})),
            TimerState::Idle
        );
        assert_eq!(
            of(
                serde_json::json!({"running": true, "mode": "focus", "phase": "break", "over": true})
            ),
            TimerState::Break
        );
        assert_eq!(
            of(serde_json::json!({"running": true, "mode": "focus", "phase": "work"})),
            TimerState::Work
        );
    }

    #[test]
    fn each_status_family_pairs_one_glyph_decision_with_one_ink() {
        assert_eq!(QueueState::Diverged.mark().ink, Ink::Danger);
        assert_eq!(QueueState::Synced.mark().ink, Ink::Success);
        assert_eq!(QueueState::Queued.mark().glyph, t::GLYPH_WORK_QUEUED);
        assert_eq!(PaceVerdict::OnPace.mark().glyph, t::GLYPH_LEVEL_SUCCESS);
        assert_eq!(PaceVerdict::Behind.mark().ink, Ink::Warn);
        assert_eq!(Severity::Error.mark().glyph, t::GLYPH_LEVEL_ERROR);
        assert_eq!(WorkState::Ended.mark().glyph, t::GLYPH_WORK_ENDED);
        assert_eq!(Act::Ended.mark(), WorkState::Ended.mark());
    }

    #[test]
    fn a_mark_painted_for_a_pipe_is_plain_and_for_a_terminal_wears_its_ink() {
        let mark = QueueState::Diverged.mark();
        assert_eq!(mark.painted(piped()), t::GLYPH_WORK_DROPPED.unicode);
        assert!(mark.painted(coloured()).starts_with("\x1b[38;5;"));
    }
}
