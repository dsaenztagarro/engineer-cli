// Generated from design/tokens.toml by tests/tokens.rs. Do not edit:
// `UPDATE_TOKENS=1 cargo test --test tokens` regenerates it, and CI fails when it drifts.
//
// One xterm-256 index per colour decision, and one glyph per glyph decision
// with its three forms. Options are not emitted, because a surface names
// where a colour or a mark applies, never the hue or the icon itself.

// Every decision is emitted, including the terminal's own foreground and ground,
// which nothing paints.
#![allow(dead_code)]

use super::theme::Glyph;

pub const ACCENT: u8 = 105; // #8787ff, periwinkle
pub const ACCENT_DIM: u8 = 103; // #8787af, heather
pub const RULE: u8 = 244; // #808080, grey
pub const RIBBON: u8 = 238; // #444444, charcoal
pub const RIBBON_KEY: u8 = 105; // #8787ff, periwinkle
pub const RIBBON_LABEL: u8 = 250; // #bcbcbc, silver
pub const TEXT_PRIMARY: u8 = 253; // #dadada, ink
pub const TEXT_SECONDARY: u8 = 244; // #808080, grey
pub const TEXT_INVERSE: u8 = 233; // #121212, paper
pub const SURFACE: u8 = 233; // #121212, paper
pub const ERROR: u8 = 167; // #d75f5f, red
pub const NOTICE_SUCCESS: u8 = 108; // #87af87, sage
pub const NOTICE_WARNING: u8 = 179; // #d7af5f, amber
pub const WARNING: u8 = 179; // #d7af5f, amber

/// U+F02FC, U+2139, or `i`.
pub const GLYPH_LEVEL_INFO: Glyph = Glyph {
    name: "level-info",
    nerd: "\u{f02fc}",
    unicode: "\u{2139}",
    ascii: "i",
    sequence: false,
};

/// U+F012C, U+2713, or `+`.
pub const GLYPH_LEVEL_SUCCESS: Glyph = Glyph {
    name: "level-success",
    nerd: "\u{f012c}",
    unicode: "\u{2713}",
    ascii: "+",
    sequence: false,
};

/// U+F0026, U+26A0, or `!`.
pub const GLYPH_LEVEL_WARN: Glyph = Glyph {
    name: "level-warn",
    nerd: "\u{f0026}",
    unicode: "\u{26a0}",
    ascii: "!",
    sequence: false,
};

/// U+F0159, U+2716, or `x`.
pub const GLYPH_LEVEL_ERROR: Glyph = Glyph {
    name: "level-error",
    nerd: "\u{f0159}",
    unicode: "\u{2716}",
    ascii: "x",
    sequence: false,
};

/// U+F0765, U+25CF, or `*`.
pub const GLYPH_STATUS_RUN: Glyph = Glyph {
    name: "status-run",
    nerd: "\u{f0765}",
    unicode: "\u{25cf}",
    ascii: "*",
    sequence: false,
};

/// U+F1396, U+25D0, or `~`.
pub const GLYPH_STATUS_IDLE_RUN: Glyph = Glyph {
    name: "status-idle-run",
    nerd: "\u{f1396}",
    unicode: "\u{25d0}",
    ascii: "~",
    sequence: false,
};

/// U+F03E4, U+2016, or `=`.
pub const GLYPH_STATUS_PAUSE: Glyph = Glyph {
    name: "status-pause",
    nerd: "\u{f03e4}",
    unicode: "\u{2016}",
    ascii: "=",
    sequence: false,
};

/// U+F0766, U+25CB, or `o`.
pub const GLYPH_STATUS_OFF: Glyph = Glyph {
    name: "status-off",
    nerd: "\u{f0766}",
    unicode: "\u{25cb}",
    ascii: "o",
    sequence: false,
};

/// U+F070B, U+25C6, or `#`.
pub const GLYPH_STATUS_FOCUS: Glyph = Glyph {
    name: "status-focus",
    nerd: "\u{f070b}",
    unicode: "\u{25c6}",
    ascii: "#",
    sequence: false,
};

/// U+F0374, U+2014, or `-`.
pub const GLYPH_PUNCT_DASH: Glyph = Glyph {
    name: "punct-dash",
    nerd: "\u{f0374}",
    unicode: "\u{2014}",
    ascii: "-",
    sequence: false,
};

/// U+F01D8, U+2026, or `.`.
pub const GLYPH_PUNCT_ELLIPSIS: Glyph = Glyph {
    name: "punct-ellipsis",
    nerd: "\u{f01d8}",
    unicode: "\u{2026}",
    ascii: ".",
    sequence: false,
};

/// U+F0311, U+21B5, or `>`.
pub const GLYPH_KEY_ENTER: Glyph = Glyph {
    name: "key-enter",
    nerd: "\u{f0311}",
    unicode: "\u{21b5}",
    ascii: ">",
    sequence: false,
};

/// U+F1050, U+23B5, or `_`.
pub const GLYPH_KEY_SPACE: Glyph = Glyph {
    name: "key-space",
    nerd: "\u{f1050}",
    unicode: "\u{23b5}",
    ascii: "_",
    sequence: false,
};

/// U+F0312, U+21E5, or `|`.
pub const GLYPH_KEY_TAB: Glyph = Glyph {
    name: "key-tab",
    nerd: "\u{f0312}",
    unicode: "\u{21e5}",
    ascii: "|",
    sequence: false,
};

/// U+E0D7, U+2590, or `[`.
pub const GLYPH_RIBBON_OPEN: Glyph = Glyph {
    name: "ribbon-open",
    nerd: "\u{e0d7}",
    unicode: "\u{2590}",
    ascii: "[",
    sequence: false,
};

/// U+E0B0, U+258C, or `]`.
pub const GLYPH_RIBBON_CLOSE: Glyph = Glyph {
    name: "ribbon-close",
    nerd: "\u{e0b0}",
    unicode: "\u{258c}",
    ascii: "]",
    sequence: false,
};

/// U+F0132, U+2611, or `x`.
pub const GLYPH_CHECK_ON: Glyph = Glyph {
    name: "check-on",
    nerd: "\u{f0132}",
    unicode: "\u{2611}",
    ascii: "x",
    sequence: false,
};

/// U+F0131, U+2610, or `-`.
pub const GLYPH_CHECK_OFF: Glyph = Glyph {
    name: "check-off",
    nerd: "\u{f0131}",
    unicode: "\u{2610}",
    ascii: "-",
    sequence: false,
};

/// U+F005D, U+2191, or `^`.
pub const GLYPH_SCROLL_UP: Glyph = Glyph {
    name: "scroll-up",
    nerd: "\u{f005d}",
    unicode: "\u{2191}",
    ascii: "^",
    sequence: false,
};

/// U+F0045, U+2193, or `v`.
pub const GLYPH_SCROLL_DOWN: Glyph = Glyph {
    name: "scroll-down",
    nerd: "\u{f0045}",
    unicode: "\u{2193}",
    ascii: "v",
    sequence: false,
};

/// U+F0A9E U+F0A9F U+F0AA0 U+F0AA1 U+F0AA2 U+F0AA3 U+F0AA4 U+F0AA5, U+280B U+2819 U+2839 U+2838 U+283C U+2834 U+2826 U+2827 U+2807 U+280F, or `|/-\`.
pub const GLYPH_SPINNER: Glyph = Glyph {
    name: "spinner",
    nerd: "\u{f0a9e}\u{f0a9f}\u{f0aa0}\u{f0aa1}\u{f0aa2}\u{f0aa3}\u{f0aa4}\u{f0aa5}",
    unicode: "\u{280b}\u{2819}\u{2839}\u{2838}\u{283c}\u{2834}\u{2826}\u{2827}\u{2807}\u{280f}",
    ascii: "|/-\\",
    sequence: true,
};

/// U+F051F, U+25D4, or `%`.
pub const GLYPH_WORK_QUEUED: Glyph = Glyph {
    name: "work-queued",
    nerd: "\u{f051f}",
    unicode: "\u{25d4}",
    ascii: "%",
    sequence: false,
};

/// U+F0552, U+2191, or `^`.
pub const GLYPH_WORK_BACKLOG: Glyph = Glyph {
    name: "work-backlog",
    nerd: "\u{f0552}",
    unicode: "\u{2191}",
    ascii: "^",
    sequence: false,
};

/// U+F0156, U+2717, or `x`.
pub const GLYPH_WORK_DROPPED: Glyph = Glyph {
    name: "work-dropped",
    nerd: "\u{f0156}",
    unicode: "\u{2717}",
    ascii: "x",
    sequence: false,
};

/// U+F04DB, U+25A0, or `#`.
pub const GLYPH_WORK_ENDED: Glyph = Glyph {
    name: "work-ended",
    nerd: "\u{f04db}",
    unicode: "\u{25a0}",
    ascii: "#",
    sequence: false,
};

/// U+F023B, U+2691, or `@`.
pub const GLYPH_WORK_BOUND: Glyph = Glyph {
    name: "work-bound",
    nerd: "\u{f023b}",
    unicode: "\u{2691}",
    ascii: "@",
    sequence: false,
};

/// U+F040A, U+25B6, or `*`.
pub const GLYPH_WORK_START_BARE: Glyph = Glyph {
    name: "work-start-bare",
    nerd: "\u{f040a}",
    unicode: "\u{25b6}",
    ascii: "*",
    sequence: false,
};

/// U+F0415, U+271A, or `+`.
pub const GLYPH_WORK_NEW: Glyph = Glyph {
    name: "work-new",
    nerd: "\u{f0415}",
    unicode: "\u{271a}",
    ascii: "+",
    sequence: false,
};

/// U+F035F, U+25B8, or `>`.
pub const GLYPH_WORK_KEEP: Glyph = Glyph {
    name: "work-keep",
    nerd: "\u{f035f}",
    unicode: "\u{25b8}",
    ascii: ">",
    sequence: false,
};

/// U+F02DA, U+223C, or `~`.
pub const GLYPH_WORK_STALE: Glyph = Glyph {
    name: "work-stale",
    nerd: "\u{f02da}",
    unicode: "\u{223c}",
    ascii: "~",
    sequence: false,
};

/// U+F0687, U+25E7, or `-`.
pub const GLYPH_WAITING_CALM: Glyph = Glyph {
    name: "waiting-calm",
    nerd: "\u{f0687}",
    unicode: "\u{25e7}",
    ascii: "-",
    sequence: false,
};

/// U+F05CE, U+25BE, or `!`.
pub const GLYPH_WAITING_URGENT: Glyph = Glyph {
    name: "waiting-urgent",
    nerd: "\u{f05ce}",
    unicode: "\u{25be}",
    ascii: "!",
    sequence: false,
};
