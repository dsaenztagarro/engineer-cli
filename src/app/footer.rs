//! What the footer offers: the keys a screen declares, the two prefixes and
//! the keys that complete them, and the one place all of it becomes
//! `cli_ui`'s ribbons.
//!
//! A state at rest offers `<?> help` first, which never leaves, then its own
//! keys in the order it teaches them, then `<g> go to` and `<space> leader`,
//! whose completions are hinted only behind them, once one is pressed. As the
//! row narrows the screen's actions leave first, from the last; then its
//! motions and the keys that close the row, from the last; then the leader,
//! and `<g> go to` last of all. The keymap asks the same `Keys` whether a key
//! begins a prefix and whether the state owns the keyboard, and the `?` line
//! reads the same completion tables, so the row, the help and the keys cannot
//! disagree.

use cli_ui::{Hint, Lead, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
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
    /// Whether the prefixes, `?` and the screen's own keymap reach this state:
    /// not while a field, a picker or a prompt owns the keyboard.
    at_rest: bool,
    /// Whether `q` quits from a state that owns the keyboard.
    quits: bool,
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

/// Where an offer stands in the row, and when it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// In the screen's order, leaving after every action.
    Motion,
    /// In the screen's order, leaving first.
    Action,
    /// After the prefixes, leaving with the motions.
    Tail,
}

impl Keys {
    /// The keys of a screen at rest, which the prefixes and `?` reach.
    pub fn new() -> Self {
        Keys {
            offers: Vec::new(),
            at_rest: true,
            quits: false,
            mode: None,
        }
    }

    /// The keys of a state that owns the keyboard, a field, a picker or a
    /// prompt: a key it does not take does nothing, so `g`, `<space>` and `?`
    /// are not prefixes or help and the screen underneath sees no key.
    pub fn owned() -> Self {
        Keys {
            at_rest: false,
            ..Keys::new()
        }
    }

    /// The keys of a search being typed.
    pub fn search() -> Self {
        Keys::owned()
            .act("enter", "apply")
            .motion("n/N", "next match")
            .always("esc", "cancel")
    }

    /// The row led by an editing mode's name.
    pub fn mode(self, name: &'static str) -> Self {
        Keys {
            mode: Some(name),
            ..self
        }
    }

    /// A motion pair such as `j/k`: one hint, leaving after every action.
    pub fn motion(self, keys: &str, label: &str) -> Self {
        self.offer(keys, label, Place::Motion, true)
    }

    /// An action, leaving after the ones declared after it.
    pub fn act(self, key: &str, label: &str) -> Self {
        self.offer(key, label, Place::Action, true)
    }

    /// An action the screen cannot perform now: it keeps its place, unfilled.
    pub fn act_if(self, available: bool, key: &str, label: &str) -> Self {
        self.offer(key, label, Place::Action, available)
    }

    /// A key that closes the row, after the prefixes: the command line, quit,
    /// or the way out of a state.
    pub fn always(self, key: &str, label: &str) -> Self {
        self.offer(key, label, Place::Tail, true)
    }

    /// `q quit`, which a state that owns the keyboard keeps as its own key.
    pub fn quits(self) -> Self {
        Keys {
            quits: true,
            ..self.always("q", "quit")
        }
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

    /// The prefixes this state offers: none unless it is at rest, and not one
    /// whose key the screen binds to an action of its own.
    fn prefixes(&self) -> impl Iterator<Item = Prefix> + '_ {
        [Prefix::GoTo, Prefix::Leader].into_iter().filter(|prefix| {
            self.at_rest && self.offers.iter().all(|offer| offer.key != prefix.key())
        })
    }

    /// The prefix `key` begins in this state, if it offers one.
    pub fn begins(&self, key: KeyEvent) -> Option<Prefix> {
        self.prefixes().find(|prefix| prefix.begun_by(key))
    }

    /// Whether a field, a picker or a prompt owns the keyboard in this state.
    pub fn owns_the_keyboard(&self) -> bool {
        !self.at_rest
    }

    /// What a key the state does not take does while it owns the keyboard:
    /// quit, where it declares it, and nothing otherwise.
    pub fn unclaimed(&self, key: KeyEvent) -> Option<Action> {
        let quit = key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::NONE;
        (self.quits && quit).then_some(Action::Quit)
    }

    /// The ribbons in the row's order: `<?> help`, the screen's motions and
    /// actions, the prefixes, then the keys that close the row. Ranked so the
    /// actions leave first, from the last, then the motions and closing keys,
    /// from the last, then the leader, then go to; help never leaves.
    fn ribbons(&self) -> Vec<Hint<'_>> {
        let (closing, opening): (Vec<&Offer>, Vec<&Offer>) = self
            .offers
            .iter()
            .partition(|offer| offer.place == Place::Tail);
        let closes = closing.len();
        let row: Vec<&Offer> = opening.into_iter().chain(closing).collect();
        let actions = row.iter().filter(|o| o.place == Place::Action).count();
        let standing = row.len() - actions;
        let (mut action_at, mut standing_at) = (0, 0);
        let mut ranked: Vec<Hint<'_>> = row
            .iter()
            .map(|offer| {
                let order = if offer.place == Place::Action {
                    action_at += 1;
                    actions + 1 - action_at
                } else {
                    standing_at += 1;
                    actions + standing + 1 - standing_at
                };
                let hint = Hint::ranked(&offer.key, &offer.label, &offer.label, rank(order));
                if offer.available {
                    hint
                } else {
                    hint.unavailable()
                }
            })
            .collect();
        let above = actions + standing;
        let prefixes = self.prefixes().map(|prefix| {
            let order = above
                + match prefix {
                    Prefix::GoTo => 2,
                    Prefix::Leader => 1,
                };
            Hint::ranked(prefix.key(), prefix.word(), prefix.word(), rank(order))
        });
        let tail = ranked.split_off(row.len() - closes);
        let mut hints: Vec<Hint<'_>> = Vec::with_capacity(row.len() + 3);
        if self.at_rest {
            hints.push(Hint::fixed("?", "help"));
        }
        hints.extend(ranked);
        hints.extend(prefixes);
        hints.extend(tail);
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

    /// Whether `key` is the one that begins it.
    fn begun_by(self, key: KeyEvent) -> bool {
        match self {
            Prefix::GoTo => key.code == KeyCode::Char('g') && key.modifiers == KeyModifiers::NONE,
            Prefix::Leader => key.code == KeyCode::Char(' '),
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

/// The line `?` shows: the keys every list shares, then each prefix with every
/// completion it hints.
pub fn help() -> String {
    let prefixes = [Prefix::GoTo, Prefix::Leader].map(|prefix| {
        let completions: Vec<String> = prefix
            .completions()
            .iter()
            .filter_map(|done| done.label.map(|label| format!("{} {label}", done.key)))
            .collect();
        format!(
            "{} {}: {}",
            prefix.key(),
            prefix.word(),
            completions.join(", ")
        )
    });
    format!(
        "help: j/k move · G bottom · / search · : command · q quit · {}",
        prefixes.join(" · ")
    )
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
                "<?> help",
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

    /// The ribbons of `keys` in the order they leave as the row narrows.
    fn departures(keys: &Keys) -> Vec<String> {
        let mut shown = ribbons(&offered(keys, 400, &palette()));
        let mut left = Vec::new();
        for cols in (0..400).rev() {
            let now = ribbons(&offered(keys, cols, &palette()));
            left.extend(shown.iter().filter(|r| !now.contains(r)).cloned());
            shown = now;
        }
        left
    }

    #[test]
    fn a_narrow_footer_lets_actions_leave_first_then_motions_and_closing_keys_then_the_prefixes() {
        let leader = format!("<{}> leader", palette().glyphs().key_space);
        assert_eq!(
            departures(&keys()),
            [
                "<a> +activity",
                "<r> refresh",
                "<q> quit",
                "<:> cmd",
                "<j/k> move",
                &leader,
                "<g> go to",
            ]
        );
    }

    #[test]
    fn help_never_leaves_a_footer_at_rest() {
        let row = ribbons(&offered(&keys(), 12, &palette()));
        assert_eq!(row, ["<?> help"]);
        let owned = Keys::owned().act("enter", "set").always("esc", "cancel");
        assert!(!text(&offered(&owned, 200, &palette())).contains("help"));
    }

    #[test]
    fn the_leader_leaves_before_go_to() {
        let row = ribbons(&offered(&home().keys(), 30, &palette()));
        assert_eq!(row, ["<?> help", "<g> go to"]);
    }

    /// The narrowest terminal the screen is drawn in.
    const NARROWEST: usize = 40;

    /// A declaration of every kind of key at once, each label long, so the
    /// row it draws is wider than any screen's.
    fn every_kind_of_key(keys: Keys) -> Keys {
        let long = "a label longer than the narrowest row is wide";
        keys.mode("INSERT")
            .motion("j/k", long)
            .motion("[/]", long)
            .motion("n/N", long)
            .act("enter", long)
            .act_if(false, "x", long)
            .always(":", long)
            .always("q", long)
            .always("esc", long)
    }

    #[test]
    fn every_footer_fits_the_narrowest_terminal_whatever_its_screen_declares() {
        let fits = |line: Line<'_>, what: &str| {
            assert!(
                line.width() <= NARROWEST,
                "{what} is {} cells: {}",
                line.width(),
                text(&line)
            );
        };
        for keys in [Keys::new(), Keys::owned(), Keys::search()] {
            fits(
                offered(&every_kind_of_key(keys), NARROWEST, &palette()),
                "every kind of key",
            );
        }
        for kind in ScreenKind::ALL {
            let screen = Screen::new(kind);
            fits(offered(&screen.keys(), NARROWEST, &palette()), kind.title());
            for prefix in [Prefix::GoTo, Prefix::Leader] {
                fits(
                    pending(prefix, &screen, NARROWEST, &palette()),
                    prefix.word(),
                );
            }
        }
    }

    #[test]
    fn an_action_the_screen_cannot_perform_keeps_its_place_unfilled() {
        let keys = Keys::new()
            .act("r", "refresh")
            .act_if(false, "x", "drop")
            .act("a", "+activity");
        let line = offered(&keys, 200, &palette());
        let row = ribbons(&line);
        assert_eq!(&row[1..4], ["<r> refresh", "<x> drop", "<a> +activity"]);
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
    fn the_help_line_names_every_key_each_prefix_hints() {
        let help = help();
        for prefix in [Prefix::GoTo, Prefix::Leader] {
            let lead = format!("{} {}: ", prefix.key(), prefix.word());
            let listed = help
                .split(" · ")
                .find_map(|part| part.strip_prefix(&lead))
                .unwrap_or_else(|| panic!("{lead} in {help}"));
            let listed: Vec<&str> = listed.split(", ").collect();
            let hinted: Vec<String> = prefix
                .completions()
                .iter()
                .filter_map(|done| done.label.map(|label| format!("{} {label}", done.key)))
                .collect();
            assert_eq!(listed, hinted, "{help}");
        }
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
