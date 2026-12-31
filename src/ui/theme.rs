use std::io::IsTerminal;

use cli_ui::{GlyphForm, Glyphs, Theme};
use ratatui::style::Color;

use super::tokens;

/// The colours both faces paint text with, named once for the screen and the
/// headless verbs alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Accent,
    Muted,
    // The token set names no colour for a work state, so pace, pills and queue
    // states borrow the notice decisions whose hues they share.
    Success,
    Warn,
    Danger,
}

impl Ink {
    pub const fn index(self) -> u8 {
        match self {
            Ink::Accent => tokens::ACCENT,
            Ink::Muted => tokens::TEXT_SECONDARY,
            Ink::Success => tokens::NOTICE_SUCCESS,
            Ink::Warn => tokens::NOTICE_WARNING,
            Ink::Danger => tokens::ERROR,
        }
    }
}

/// One glyph decision of the token set in its three forms. A sequence's
/// forms are its frames, one cell each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub name: &'static str,
    pub nerd: &'static str,
    pub unicode: &'static str,
    pub ascii: &'static str,
    pub sequence: bool,
}

/// Colour only on a terminal, and never under `NO_COLOR`.
fn colour_on(terminal: bool, no_color: bool) -> bool {
    terminal && !no_color
}

/// Whether `NO_COLOR` asks for no colour: set and not empty, as no-color.org
/// defines it.
fn no_color(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

/// The glyph form output is drawn in, and the signal that chose it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Form {
    pub form: GlyphForm,
    pub reason: FormReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormReason {
    /// A pipe, a file or a log, whose reader may have no icon font.
    NotATerminal,
    /// `cli_ui`'s rule, from the declared form and the locale.
    Rule(cli_ui::GlyphReason),
}

impl FormReason {
    pub fn word(self) -> &'static str {
        match self {
            FormReason::NotATerminal => "not_a_terminal",
            FormReason::Rule(reason) => reason.word(),
        }
    }
}

/// The form `declared` draws under the locale the three variables name,
/// decided by `cli_ui::glyph_form`. Output that is not a terminal never takes
/// the icon-font form: where the rule chooses it there, Unicode is drawn.
pub fn glyph_form(
    terminal: bool,
    declared: Option<GlyphForm>,
    lc_all: Option<&str>,
    lc_ctype: Option<&str>,
    lang: Option<&str>,
) -> Form {
    let chosen = cli_ui::glyph_form(declared, cli_ui::locale(lc_all, lc_ctype, lang));
    if !terminal && chosen.form == GlyphForm::Nerd {
        return Form {
            form: GlyphForm::Unicode,
            reason: FormReason::NotATerminal,
        };
    }
    Form {
        form: chosen.form,
        reason: FormReason::Rule(chosen.reason),
    }
}

/// Whether output is coloured and which form its glyphs take, each decided
/// once from its own inputs and handed to everything that paints, none of
/// which checks a terminal, `NO_COLOR` or the locale again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    colour: bool,
    form: Form,
}

impl Palette {
    pub fn new(colour: bool, form: Form) -> Self {
        Palette { colour, form }
    }

    /// Colour from whether the output is a terminal and the value of
    /// `NO_COLOR`; the form from whether it is a terminal, the declared form
    /// and `LC_ALL`, `LC_CTYPE` and `LANG`, in that order.
    pub fn decide(
        terminal: bool,
        no_color_var: Option<&std::ffi::OsStr>,
        declared: Option<GlyphForm>,
        [lc_all, lc_ctype, lang]: [Option<&str>; 3],
    ) -> Self {
        Palette::new(
            colour_on(terminal, no_color(no_color_var)),
            glyph_form(terminal, declared, lc_all, lc_ctype, lang),
        )
    }

    /// The palette of a headless verb's standard output, under the form the
    /// config declares.
    pub fn headless(declared: Option<GlyphForm>) -> Self {
        Palette::from_env(std::io::stdout().is_terminal(), declared)
    }

    /// The palette of the screen, which draws on a terminal by the time it
    /// draws at all.
    pub fn screen(declared: Option<GlyphForm>) -> Self {
        Palette::from_env(true, declared)
    }

    fn from_env(terminal: bool, declared: Option<GlyphForm>) -> Self {
        let var = |name| std::env::var(name).ok();
        let (lc_all, lc_ctype, lang) = (var("LC_ALL"), var("LC_CTYPE"), var("LANG"));
        let palette = Palette::decide(
            terminal,
            std::env::var_os("NO_COLOR").as_deref(),
            declared,
            [lc_all.as_deref(), lc_ctype.as_deref(), lang.as_deref()],
        );
        tracing::debug!(
            terminal,
            colour = palette.colour,
            glyphs = palette.form().word(),
            reason = palette.form.reason.word(),
            "palette decided"
        );
        palette
    }

    pub fn coloured(&self) -> bool {
        self.colour
    }

    pub fn form(&self) -> GlyphForm {
        self.form.form
    }

    /// `glyph` in the chosen form; a sequence, all of its frames.
    pub fn glyph(&self, glyph: Glyph) -> &'static str {
        match self.form.form {
            GlyphForm::Nerd => glyph.nerd,
            GlyphForm::Unicode => glyph.unicode,
            GlyphForm::Ascii => glyph.ascii,
        }
    }

    /// The colour of `ink`, or the terminal's own when uncoloured.
    pub fn ink(&self, ink: Ink) -> Color {
        self.role(ink.index())
    }

    /// Text in `ink`, or in the terminal's own colours when uncoloured.
    pub fn style_of(&self, ink: Ink) -> ratatui::style::Style {
        ratatui::style::Style::default().fg(self.ink(ink))
    }

    /// The ellipsis of a text a widget cut short, in the chosen form.
    pub fn ellipsis(&self) -> &'static str {
        self.glyph(tokens::GLYPH_PUNCT_ELLIPSIS)
    }

    /// A role in its token's colour, or the terminal's own when uncoloured.
    fn role(&self, index: u8) -> Color {
        if self.colour {
            Color::Indexed(index)
        } else {
            Color::Reset
        }
    }
}

impl Theme for Palette {
    fn accent(&self) -> Color {
        self.role(tokens::ACCENT)
    }
    fn accent_dim(&self) -> Color {
        self.role(tokens::ACCENT_DIM)
    }
    fn text_secondary(&self) -> Color {
        self.role(tokens::TEXT_SECONDARY)
    }
    fn text_inverse(&self) -> Color {
        self.role(tokens::TEXT_INVERSE)
    }
    fn ribbon(&self) -> Color {
        self.role(tokens::RIBBON)
    }
    fn ribbon_key(&self) -> Color {
        self.role(tokens::RIBBON_KEY)
    }
    fn ribbon_label(&self) -> Color {
        self.role(tokens::RIBBON_LABEL)
    }
    fn rule(&self) -> Color {
        self.role(tokens::RULE)
    }
    fn error(&self) -> Color {
        self.role(tokens::ERROR)
    }
    fn notice_success(&self) -> Color {
        self.role(tokens::NOTICE_SUCCESS)
    }
    fn notice_warning(&self) -> Color {
        self.role(tokens::NOTICE_WARNING)
    }
    fn warning(&self) -> Color {
        self.role(tokens::WARNING)
    }
    fn glyphs(&self) -> Glyphs {
        Glyphs {
            level_info: self.glyph(tokens::GLYPH_LEVEL_INFO),
            level_success: self.glyph(tokens::GLYPH_LEVEL_SUCCESS),
            level_warn: self.glyph(tokens::GLYPH_LEVEL_WARN),
            level_error: self.glyph(tokens::GLYPH_LEVEL_ERROR),
            punct_dash: self.glyph(tokens::GLYPH_PUNCT_DASH),
            punct_ellipsis: self.glyph(tokens::GLYPH_PUNCT_ELLIPSIS),
            key_enter: self.glyph(tokens::GLYPH_KEY_ENTER),
            key_space: self.glyph(tokens::GLYPH_KEY_SPACE),
            scroll_up: self.glyph(tokens::GLYPH_SCROLL_UP),
            scroll_down: self.glyph(tokens::GLYPH_SCROLL_DOWN),
            spinner: self.glyph(tokens::GLYPH_SPINNER),
            ribbon_open: self.glyph(tokens::GLYPH_RIBBON_OPEN),
            ribbon_close: self.glyph(tokens::GLYPH_RIBBON_CLOSE),
        }
    }
}

/// Paint headless output in an ink, or leave it plain.
pub fn paint(s: &str, ink: Ink, palette: Palette) -> String {
    if palette.coloured() {
        format!("\x1b[38;5;{}m{s}\x1b[0m", ink.index())
    } else {
        s.to_string()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::ffi::OsStr;

    const UTF8: Option<&str> = Some("en_GB.UTF-8");

    /// What a pipe draws: no colour, the Unicode form.
    pub fn piped() -> Palette {
        Palette::new(false, glyph_form(false, None, None, None, UTF8))
    }

    /// A UTF-8 terminal's palette when the config declares `declared`.
    pub fn terminal_declaring(declared: Option<GlyphForm>) -> Palette {
        Palette::decide(true, None, declared, [None, None, UTF8])
    }

    /// A pipe's palette when the config declares `declared`.
    pub fn piped_declaring(declared: Option<GlyphForm>) -> Palette {
        Palette::decide(false, None, declared, [None, None, UTF8])
    }

    /// What no headless verb prints to a pipe: a character of an icon font,
    /// in either private-use range.
    pub fn assert_no_private_use(lines: &[String]) {
        for line in lines {
            for c in line.chars() {
                assert!(
                    !matches!(u32::from(c), 0xE000..=0xF8FF | 0xF0000..),
                    "private-use codepoint {c:?} in {line:?}"
                );
            }
        }
    }

    /// What a pipe draws for `mark`: the Unicode form every script reads today.
    pub fn drawn(mark: crate::ui::marks::Mark) -> &'static str {
        mark.text(&piped())
    }

    /// What a UTF-8 terminal draws for `mark` with nothing declared: the
    /// icon-font form the screens render in their tests.
    pub fn on_screen(mark: crate::ui::marks::Mark) -> &'static str {
        mark.text(&coloured())
    }

    /// What a UTF-8 terminal draws with nothing declared: colour, the icon-font form.
    pub fn coloured() -> Palette {
        Palette::new(true, glyph_form(true, None, None, None, UTF8))
    }

    fn form(terminal: bool, declared: Option<GlyphForm>, lang: Option<&str>) -> GlyphForm {
        glyph_form(terminal, declared, None, None, lang).form
    }

    #[test]
    fn a_terminal_with_a_utf8_locale_draws_the_icon_font_form_unless_the_config_declares_another() {
        assert_eq!(form(true, None, UTF8), GlyphForm::Nerd);
        for declared in GlyphForm::ALL {
            assert_eq!(form(true, Some(declared), UTF8), declared);
        }
    }

    #[test]
    fn a_terminal_in_another_character_set_draws_ascii_whatever_the_config_declares() {
        for declared in [None, Some(GlyphForm::Nerd), Some(GlyphForm::Unicode)] {
            assert_eq!(form(true, declared, Some("C")), GlyphForm::Ascii);
            assert_eq!(
                glyph_form(true, declared, Some("POSIX"), UTF8, UTF8).form,
                GlyphForm::Ascii,
                "LC_ALL wins over LC_CTYPE and LANG"
            );
        }
    }

    #[test]
    fn output_that_is_not_a_terminal_never_takes_the_icon_font_form() {
        assert_eq!(
            glyph_form(false, None, None, None, UTF8),
            Form {
                form: GlyphForm::Unicode,
                reason: FormReason::NotATerminal
            }
        );
        assert_eq!(form(false, Some(GlyphForm::Nerd), UTF8), GlyphForm::Unicode);
        assert_eq!(form(false, Some(GlyphForm::Ascii), UTF8), GlyphForm::Ascii);
        assert_eq!(form(false, None, Some("C")), GlyphForm::Ascii);
    }

    #[test]
    fn the_themes_glyphs_are_the_marks_of_the_chosen_form() {
        let drawn = |declared| {
            Palette::new(true, glyph_form(true, Some(declared), None, None, UTF8)).glyphs()
        };
        let nerd = drawn(GlyphForm::Nerd);
        assert_eq!(nerd.ribbon_open, tokens::GLYPH_RIBBON_OPEN.nerd);
        assert_eq!(nerd.level_warn, tokens::GLYPH_LEVEL_WARN.nerd);
        assert_eq!(nerd.spinner, tokens::GLYPH_SPINNER.nerd);
        let unicode = drawn(GlyphForm::Unicode);
        assert_eq!(unicode.ribbon_close, tokens::GLYPH_RIBBON_CLOSE.unicode);
        assert_eq!(unicode.key_enter, tokens::GLYPH_KEY_ENTER.unicode);
        assert_eq!(unicode.scroll_up, tokens::GLYPH_SCROLL_UP.unicode);
        assert_eq!(unicode.scroll_down, tokens::GLYPH_SCROLL_DOWN.unicode);
        let ascii = drawn(GlyphForm::Ascii);
        assert_eq!(ascii.level_error, tokens::GLYPH_LEVEL_ERROR.ascii);
        assert_eq!(ascii.punct_ellipsis, tokens::GLYPH_PUNCT_ELLIPSIS.ascii);
    }

    #[test]
    fn the_themes_colours_are_the_tokens_and_the_terminals_own_when_uncoloured() {
        let form = glyph_form(true, None, None, None, UTF8);
        assert_eq!(
            Palette::new(true, form).ribbon(),
            Color::Indexed(tokens::RIBBON)
        );
        assert_eq!(Palette::new(false, form).ribbon(), Color::Reset);
    }

    #[test]
    fn no_color_moves_the_colour_and_never_the_glyph_form() {
        let with = Palette::decide(true, Some(OsStr::new("1")), None, [None, None, UTF8]);
        let without = Palette::decide(true, None, None, [None, None, UTF8]);
        assert!(!with.coloured() && without.coloured());
        assert_eq!(with.form(), without.form());
    }

    #[test]
    fn the_locale_and_the_declared_form_move_the_glyph_form_and_never_the_colour() {
        for (declared, lang) in [(None, Some("C")), (Some(GlyphForm::Ascii), UTF8)] {
            let palette = Palette::decide(true, None, declared, [None, None, lang]);
            assert_eq!(palette.form(), GlyphForm::Ascii);
            assert!(palette.coloured());
        }
    }

    #[test]
    fn headless_output_is_uncoloured_when_not_a_terminal() {
        assert!(!colour_on(false, false));
    }

    #[test]
    fn no_color_keeps_a_terminal_uncoloured() {
        assert!(!colour_on(true, true));
    }

    #[test]
    fn no_color_set_and_not_empty_turns_colour_off_on_the_screen_and_in_headless_output_alike() {
        for terminal in [true, false] {
            let coloured = |value: Option<&str>| {
                Palette::decide(terminal, value.map(OsStr::new), None, [None, None, UTF8])
                    .coloured()
            };
            assert!(!coloured(Some("1")));
            assert_eq!(coloured(Some("")), terminal, "empty is unset");
            assert_eq!(coloured(None), terminal);
        }
    }

    #[test]
    fn a_terminal_without_no_color_is_coloured() {
        assert!(colour_on(true, false));
    }

    #[test]
    fn headless_output_is_plain_when_colour_is_off() {
        assert_eq!(paint("diverged", Ink::Danger, piped()), "diverged");
    }

    #[test]
    fn danger_ink_paints_with_the_error_token() {
        assert_eq!(
            paint("x", Ink::Danger, coloured()),
            format!("\x1b[38;5;{}mx\x1b[0m", tokens::ERROR)
        );
    }
}
