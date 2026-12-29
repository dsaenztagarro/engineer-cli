//! What the footer offers: the keys a screen declares, the two prefixes and
//! the keys that complete them, and the one place all of it becomes
//! `cli_ui`'s ribbons.
//!
//! A screen declares its keys in the order it teaches them; the footer ranks
//! them in that order, so a narrowing row lets the last go first, while
//! motion, `:` and quit never leave. A screen that leaves the keyboard to the
//! prefixes offers `<g> go to` and `<space> leader` after its own keys, and
//! their completions are hinted only behind them, once one is pressed.

use cli_ui::{Hint, Lead, Theme};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;

use crate::app::action::Action;
use crate::app::screens::{Screen, ScreenKind};
use crate::app::views;
use crate::ui::theme::Palette;

/// The keys a screen offers now, each named by its word, in the order the
/// screen teaches them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    offers: Vec<Offer>,
    /// Whether the prefixes reach this screen now: not while a field or a
    /// picker takes every key as it is typed.
    prefixes: bool,
    /// The editing mode the row is led by, while one is on.
    mode: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Offer {
    key: String,
    label: String,
    place: Place,
    available: bool,
}

/// Where an offer stands in the row, and whether it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Never leaves, in the screen's order.
    Motion,
    /// Leaves by rank, in the screen's order.
    Action,
    /// Never leaves, after the prefixes.
    Tail,
}

impl Keys {
    /// The keys of a screen the prefixes reach.
    pub fn new() -> Self {
        Keys {
            offers: Vec::new(),
            prefixes: true,
            mode: None,
        }
    }

    /// The keys of a state that takes every key itself, a field or a
    /// picker, so `g` and `<space>` are typed rather than pressed.
    pub fn owned() -> Self {
        Keys {
            offers: Vec::new(),
            prefixes: false,
            mode: None,
        }
    }

    /// The keys of a field in insert mode, the row led by the mode's name.
    pub fn insert() -> Self {
        Keys {
            mode: Some("INSERT"),
            ..Keys::owned()
        }
    }

    /// The keys of a search being typed.
    pub fn search() -> Self {
        Keys::owned()
            .act("enter", "apply")
            .motion("n/N", "next match")
            .always("esc", "cancel")
    }

    /// A motion pair such as `j/k`: one hint that never leaves.
    pub fn motion(self, keys: &str, label: &str) -> Self {
        self.offer(keys, label, Place::Motion, true)
    }

    /// An action, leaving after the ones declared before it.
    pub fn act(self, key: &str, label: &str) -> Self {
        self.offer(key, label, Place::Action, true)
    }

    /// An action the screen cannot perform now: it keeps its place, unfilled.
    pub fn act_if(self, available: bool, key: &str, label: &str) -> Self {
        self.offer(key, label, Place::Action, available)
    }

    /// A key that never leaves and closes the row, after the prefixes: the
    /// command line, quit, or the way out of a state.
    pub fn always(self, key: &str, label: &str) -> Self {
        self.offer(key, label, Place::Tail, true)
    }

    fn offer(mut self, key: &str, label: &str, place: Place, available: bool) -> Self {
        self.offers.push(Offer {
            key: key.to_string(),
            label: label.to_string(),
            place,
            available,
        });
        self
    }

    /// The ribbons: the screen's motions and actions, the actions ranked in
    /// order, the first highest; the prefixes, where they reach, ranked above
    /// every action; and the keys that never leave.
    fn ribbons(&self) -> Vec<Hint<'_>> {
        let actions = self
            .offers
            .iter()
            .filter(|offer| offer.place == Place::Action);
        let count = actions.count();
        let mut ranked = 0;
        let mut hints: Vec<Hint<'_>> = Vec::with_capacity(self.offers.len() + 2);
        for offer in self
            .offers
            .iter()
            .filter(|offer| offer.place != Place::Tail)
        {
            let hint = match offer.place {
                Place::Action => {
                    ranked += 1;
                    let rank = rank(count + 1 - ranked);
                    Hint::ranked(&offer.key, &offer.label, &offer.label, rank)
                }
                _ => Hint::fixed(&offer.key, &offer.label),
            };
            hints.push(if offer.available {
                hint
            } else {
                hint.unavailable()
            });
        }
        if self.prefixes {
            let top = rank(count + 1);
            for prefix in [Prefix::GoTo, Prefix::Leader] {
                if self.offers.iter().all(|offer| offer.key != prefix.key()) {
                    hints.push(Hint::ranked(
                        prefix.key(),
                        prefix.word(),
                        prefix.word(),
                        top,
                    ));
                }
            }
        }
        for offer in self
            .offers
            .iter()
            .filter(|offer| offer.place == Place::Tail)
        {
            hints.push(Hint::fixed(&offer.key, &offer.label));
        }
        hints
    }
}

#[cfg(test)]
impl Keys {
    /// The keys offered unfilled, in order.
    pub fn unavailable(&self) -> Vec<&str> {
        let offers = self.offers.iter().filter(|offer| !offer.available);
        offers.map(|offer| offer.key.as_str()).collect()
    }

    /// The row these keys draw with room for all of them, as a person reads it.
    pub fn text(&self) -> String {
        let line = offered(self, 400, &crate::ui::theme::tests::coloured());
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }
}

impl Default for Keys {
    fn default() -> Self {
        Keys::new()
    }
}

/// A rank as `cli_ui` reads it, the lowest leaving first.
fn rank(order: usize) -> u8 {
    u8::try_from(order).unwrap_or(u8::MAX)
}

/// A key pressed and waiting for a second one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prefix {
    GoTo,
    Leader,
}

/// What a completed prefix does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Go(ScreenKind),
    NextView,
    PreviousView,
    Top,
    Capture,
    Submit,
    Refresh,
}

/// One key that completes a prefix; one with no label is bound and never
/// hinted.
struct Completion {
    key: char,
    label: Option<&'static str>,
    does: Does,
}

const fn hinted(key: char, label: &'static str, does: Does) -> Completion {
    Completion {
        key,
        label: Some(label),
        does,
    }
}

const fn bound(key: char, does: Does) -> Completion {
    Completion {
        key,
        label: None,
        does,
    }
}

const GO_TO: &[Completion] = &[
    hinted('t', "next view", Does::NextView),
    hinted('T', "previous view", Does::PreviousView),
    hinted('c', "timer", Does::Go(ScreenKind::Timer)),
    hinted('p', "progress", Does::Go(ScreenKind::Progress)),
    hinted('w', "week", Does::Go(ScreenKind::Week)),
    hinted('r', "review", Does::Go(ScreenKind::Review)),
    hinted('i', "inbox", Does::Go(ScreenKind::Inbox)),
    hinted('q', "queue", Does::Go(ScreenKind::Queue)),
    hinted('h', "home", Does::Go(ScreenKind::Home)),
    hinted('b', "books", Does::Go(ScreenKind::Books)),
    hinted('n', "notes", Does::Go(ScreenKind::Notes)),
    hinted('a', "activities", Does::Go(ScreenKind::Activities)),
    hinted('g', "top", Does::Top),
];

const LEADER: &[Completion] = &[
    hinted('1', "home", Does::Go(ScreenKind::Home)),
    hinted('2', "books", Does::Go(ScreenKind::Books)),
    hinted('3', "progress", Does::Go(ScreenKind::Progress)),
    hinted('t', "timer", Does::Go(ScreenKind::Timer)),
    hinted('a', "+activity", Does::Go(ScreenKind::ActivityNew)),
    hinted('A', "activities", Does::Go(ScreenKind::Activities)),
    hinted('R', "review", Does::Go(ScreenKind::Review)),
    hinted('n', "notes", Does::Go(ScreenKind::Notes)),
    hinted('c', "+note", Does::Capture),
    hinted('s', "save", Does::Submit),
    bound('b', Does::Go(ScreenKind::Books)),
    bound('p', Does::Go(ScreenKind::Progress)),
    bound('h', Does::Go(ScreenKind::Home)),
    bound('H', Does::Go(ScreenKind::Home)),
    bound('r', Does::Refresh),
];

impl Prefix {
    /// The word its ribbon carries.
    pub fn word(self) -> &'static str {
        match self {
            Prefix::GoTo => "go to",
            Prefix::Leader => "leader",
        }
    }

    /// The key that begins it, by its word.
    fn key(self) -> &'static str {
        match self {
            Prefix::GoTo => "g",
            Prefix::Leader => "space",
        }
    }

    fn completions(self) -> &'static [Completion] {
        match self {
            Prefix::GoTo => GO_TO,
            Prefix::Leader => LEADER,
        }
    }

    /// What `key` does after this prefix on `screen`; nothing for a key that
    /// completes nothing, which cancels it.
    pub fn complete(self, key: KeyEvent, screen: &Screen) -> Option<Action> {
        let KeyCode::Char(c) = key.code else {
            return None;
        };
        let completion = self.completions().iter().find(|done| done.key == c)?;
        action(completion.does, screen)
    }
}

fn action(does: Does, screen: &Screen) -> Option<Action> {
    match does {
        Does::Go(kind) => Some(Action::Goto(kind)),
        Does::NextView => Some(Action::Goto(views::next(screen.kind()))),
        Does::PreviousView => Some(Action::Goto(views::previous(screen.kind()))),
        Does::Top => top_of(screen),
        Does::Capture => Some(Action::CaptureOpen),
        Does::Submit => Some(Action::ActivitySubmit),
        Does::Refresh => Some(Action::RefreshHome),
    }
}

/// The top of the list on `screen`, where it has one.
fn top_of(screen: &Screen) -> Option<Action> {
    use crate::app::screens::review::Stage;
    match screen {
        Screen::Books(_) => Some(Action::BooksJumpStart),
        Screen::Activities(_) => Some(Action::ActivitiesJumpStart),
        Screen::Notes(_) => Some(Action::NotesJumpStart),
        Screen::Review(s) if matches!(s.stage(), Stage::Browse) => {
            Some(Action::ReviewBrowseJumpStart)
        }
        _ => None,
    }
}

/// Whether `does` acts on `screen`: a completion that would do nothing keeps
/// its place, unfilled.
fn acts(does: Does, screen: &Screen) -> bool {
    match does {
        Does::Top => top_of(screen).is_some(),
        Does::Submit => screen.kind() == ScreenKind::ActivityNew,
        _ => true,
    }
}

/// The footer of a screen offering `keys`, in `cols` cells.
pub fn offered(keys: &Keys, cols: usize, palette: &Palette) -> Line<'static> {
    let lead = match keys.mode {
        Some(name) => Lead::Mode {
            name,
            fill: palette.accent(),
        },
        None => Lead::None,
    };
    cli_ui::footer(&keys.ribbons(), lead, Some(cols), palette)
}

/// The footer while `prefix` waits on `screen`: the prefix as the selected
/// ribbon, the keys that complete it, ranked in order, and the way out, which
/// never leaves.
pub fn pending(prefix: Prefix, screen: &Screen, cols: usize, palette: &Palette) -> Line<'static> {
    let shown: Vec<(String, &Completion)> = prefix
        .completions()
        .iter()
        .filter(|done| done.label.is_some())
        .map(|done| (done.key.to_string(), done))
        .collect();
    let count = shown.len();
    let mut hints: Vec<Hint<'_>> = shown
        .iter()
        .enumerate()
        .map(|(at, (key, done))| {
            let label = done.label.unwrap_or_default();
            let hint = Hint::ranked(key, label, label, rank(count - at));
            if acts(done.does, screen) {
                hint
            } else {
                hint.unavailable()
            }
        })
        .collect();
    hints.push(Hint::fixed("esc", "cancel"));
    let lead = Lead::Pending {
        key: prefix.key(),
        label: prefix.word(),
    };
    cli_ui::footer(&hints, lead, Some(cols), palette)
}

#[cfg(test)]
mod tests {
    //! The footer's rules, drawn as a person reads the row: what each
    //! ribbon says, and whether it is filled.

    use super::*;

    fn palette() -> Palette {
        crate::ui::theme::tests::coloured()
    }

    fn text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    /// Each ribbon's `<key> label`, in order, as the row draws it.
    fn ribbons(line: &Line<'_>) -> Vec<String> {
        let open = palette().glyphs().ribbon_open;
        let close = palette().glyphs().ribbon_close;
        text(line)
            .replace(open, "\0")
            .replace(close, "\0")
            .split('\0')
            .flat_map(|part| part.split("  "))
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// The selected ribbon's text: the one filled with the accent.
    fn selected(line: &Line<'_>) -> Option<String> {
        let accent = palette().accent();
        line.spans
            .iter()
            .find(|span| span.style.bg == Some(accent))
            .map(|span| span.content.trim().to_string())
    }

    fn home() -> Screen {
        Screen::new(ScreenKind::Home)
    }

    fn keys() -> Keys {
        Keys::new()
            .motion("j/k", "move")
            .act("r", "refresh")
            .act("a", "+activity")
            .always(":", "cmd")
            .always("q", "quit")
    }

    #[test]
    fn every_screens_footer_is_ribbons_of_its_hints() {
        let line = offered(&keys(), 200, &palette());
        let row = ribbons(&line);
        assert_eq!(
            row,
            [
                "<j/k> move",
                "<r> refresh",
                "<a> +activity",
                "<g> go to",
                &format!("<{}> leader", palette().glyphs().key_space),
                "<:> cmd",
                "<q> quit",
            ]
        );
        assert_eq!(selected(&line), None, "a screen at rest selects no ribbon");
    }

    #[test]
    fn a_screen_offers_go_to_and_the_leader_once_each_not_their_completions() {
        let row = text(&offered(&keys(), 200, &palette()));
        assert_eq!(row.matches("go to").count(), 1, "{row}");
        assert_eq!(row.matches("leader").count(), 1, "{row}");
        for completion in ["next view", "timer", "<g t>", "home"] {
            assert!(!row.contains(completion), "{completion} in {row}");
        }
    }

    #[test]
    fn a_state_that_takes_every_key_offers_no_prefix() {
        let keys = Keys::owned().act("enter", "select").always("esc", "back");
        let row = text(&offered(&keys, 200, &palette()));
        assert!(!row.contains("go to") && !row.contains("leader"), "{row}");
    }

    #[test]
    fn pressing_g_leads_the_footer_with_go_to_and_the_places_it_reaches() {
        let line = pending(Prefix::GoTo, &home(), 200, &palette());
        assert_eq!(selected(&line).as_deref(), Some("<g> go to"));
        let row = ribbons(&line);
        for place in [
            "<t> next view",
            "<T> previous view",
            "<c> timer",
            "<w> week",
            "<h> home",
        ] {
            assert!(
                row.iter().any(|ribbon| ribbon == place),
                "{place} in {row:?}"
            );
        }
        assert_eq!(row.last().map(String::as_str), Some("<esc> cancel"));
    }

    #[test]
    fn pressing_space_leads_the_footer_with_the_leader_and_its_keys() {
        let line = pending(Prefix::Leader, &home(), 200, &palette());
        let space = palette().glyphs().key_space;
        assert_eq!(selected(&line), Some(format!("<{space}> leader")));
        let row = ribbons(&line);
        for key in ["<1> home", "<t> timer", "<c> +note", "<s> save"] {
            assert!(row.iter().any(|ribbon| ribbon == key), "{key} in {row:?}");
        }
        assert_eq!(row.last().map(String::as_str), Some("<esc> cancel"));
    }

    #[test]
    fn a_narrow_pending_footer_lets_completions_leave_before_its_word_and_keeps_the_way_out() {
        let line = pending(Prefix::GoTo, &home(), 40, &palette());
        let row = ribbons(&line);
        assert_eq!(row.first().map(String::as_str), Some("<g> go to"));
        assert!(row.contains(&"<esc> cancel".to_string()), "{row:?}");
        assert!(
            !row.contains(&"<g> top".to_string()),
            "the last leaves first: {row:?}"
        );
    }

    #[test]
    fn a_narrow_footer_drops_hints_by_rank_and_keeps_the_ones_with_none() {
        let keys = Keys::new()
            .motion("j/k", "move")
            .act("r", "refresh")
            .act("a", "+activity")
            .act("c", "+note");
        let wide = ribbons(&offered(&keys, 200, &palette()));
        assert!(wide.contains(&"<c> +note".to_string()));
        let narrow = ribbons(&offered(&keys, 60, &palette()));
        assert!(narrow.contains(&"<j/k> move".to_string()), "{narrow:?}");
        assert!(narrow.contains(&"<g> go to".to_string()), "{narrow:?}");
        assert!(!narrow.contains(&"<c> +note".to_string()), "{narrow:?}");
        assert!(narrow.contains(&"<r> refresh".to_string()), "{narrow:?}");
    }

    #[test]
    fn an_action_the_screen_cannot_perform_keeps_its_place_unfilled() {
        let keys = Keys::new()
            .act("r", "refresh")
            .act_if(false, "x", "drop")
            .act("a", "+activity");
        let line = offered(&keys, 200, &palette());
        let row = ribbons(&line);
        assert_eq!(&row[..3], ["<r> refresh", "<x> drop", "<a> +activity"]);
        let drop = line
            .spans
            .iter()
            .find(|span| span.content.contains("<x>"))
            .unwrap();
        assert_eq!(drop.style.bg, None, "no fill");
        assert_eq!(drop.style.fg, Some(palette().text_secondary()), "muted");
    }

    #[test]
    fn g_g_is_unavailable_where_there_is_no_list_to_top() {
        let line = pending(Prefix::GoTo, &home(), 400, &palette());
        let top = line
            .spans
            .iter()
            .find(|span| span.content.contains("<g>") && span.style.bg != Some(palette().accent()))
            .unwrap();
        assert_eq!(top.style.bg, None);
        let books = pending(
            Prefix::GoTo,
            &Screen::new(ScreenKind::Books),
            400,
            &palette(),
        );
        let top = books
            .spans
            .iter()
            .find(|span| span.content.contains("<g>") && span.style.bg != Some(palette().accent()))
            .unwrap();
        assert_eq!(top.style.bg, Some(palette().ribbon()));
    }

    #[test]
    fn a_screen_that_binds_a_prefixs_key_to_its_own_action_offers_its_action_instead() {
        let keys = Keys::new().act("space", "pause").act("s", "end & save");
        let row = text(&offered(&keys, 200, &palette()));
        assert!(row.contains("pause"), "{row}");
        assert!(!row.contains("leader"), "{row}");
        assert!(row.contains("go to"), "{row}");
    }
}
