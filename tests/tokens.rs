//! The palette and the glyphs are generated from the design system's token
//! set, never written by hand.
//!
//! `design/tokens.toml` is vendored from engineer-cli-ds by
//! `scripts/vendor-designs.sh`, which stamps its first line with the revision
//! it came from and the SHA-256 of every byte after it. These tests fail
//! while the bytes disagree with the stamp, so an edit after vendoring cannot
//! reach a build, and they render `src/ui/tokens.rs` from the set and fail
//! when the committed module disagrees. `theme.rs` was once adapted by hand
//! from a token file that had since moved, and two of its colours failed
//! floors nobody measured.
//!
//! A glyph decision carries three forms, the icon-font (`nerd`) one, the
//! Unicode one and the ASCII one, since which a terminal draws is decided at
//! run time. A decision missing a form is refused here: a glyph with no form
//! for the terminal that needs it draws nothing there, and the missing form
//! is the design repository's to add. Each form is one cell, so a mark never
//! moves what follows it on a row, unless the decision is a `sequence`,
//! whose forms are runs of one-cell frames.
//!
//! The fixtures stand ordinary Unicode in for icon-font characters: the
//! generator treats every form alike.
//!
//! `UPDATE_TOKENS=1 cargo test --test tokens` rewrites the generated module.

use std::{env, fs, path::Path};

use ratatui::text::Span;
use sha2::{Digest, Sha256};

const TOKENS: &str = "design/tokens.toml";
const GENERATED: &str = "src/ui/tokens.rs";
const VENDOR: &str = "scripts/vendor-designs.sh";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn sha256(bytes: &str) -> String {
    Sha256::digest(bytes.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether the stamp's digest is the digest of the bytes after it.
fn faithful(file: &str) -> Result<(), String> {
    let (first, body) = file
        .split_once('\n')
        .ok_or(format!("{TOKENS} has no stamp line"))?;
    let digest = first
        .strip_prefix("# vendored from engineer-cli-ds@")
        .and_then(|rest| rest.split_once(" sha256:"))
        .and_then(|(_, rest)| rest.split(' ').next())
        .ok_or(format!(
            "{TOKENS} does not open with a vendor stamp; vendor it with `{VENDOR}`"
        ))?;
    let actual = sha256(body);
    if actual == digest {
        return Ok(());
    }
    Err(format!(
        "{TOKENS} holds bytes with digest {actual}, not the {digest} its stamp names; \
         it is vendored, so re-vendor it with `{VENDOR}` and never edit it"
    ))
}

fn stamped(body: &str) -> String {
    format!(
        "# vendored from engineer-cli-ds@{} sha256:{} — re-vendor with {VENDOR}, never edit by hand\n{body}",
        "0".repeat(40),
        sha256(body)
    )
}

#[test]
fn the_vendored_bytes_are_the_published_bytes_by_the_stamps_digest() {
    let file = fs::read_to_string(root().join(TOKENS)).expect("design/tokens.toml is readable");
    if let Err(message) = faithful(&file) {
        panic!("{message}");
    }
}

#[test]
fn an_edit_after_vendoring_fails_the_build() {
    let file = stamped(FIXTURE);
    assert_eq!(faithful(&file), Ok(()));

    let edited = file.replace("indexed    = 105", "indexed    = 104");

    let message = faithful(&edited).unwrap_err();
    assert!(message.contains(VENDOR), "{message}");
}

#[test]
fn the_committed_module_is_what_the_token_set_generates() {
    let source = fs::read_to_string(root().join(TOKENS)).expect("design/tokens.toml is readable");
    let expected = render(&source);
    let path = root().join(GENERATED);
    if env::var_os("UPDATE_TOKENS").is_some() {
        fs::write(&path, &expected).expect("src/ui/tokens.rs is writable");
        return;
    }
    let actual = fs::read_to_string(&path).unwrap_or_default();
    assert!(
        actual == expected,
        "{GENERATED} disagrees with {TOKENS}: regenerate it with \
         `UPDATE_TOKENS=1 cargo test --test tokens` rather than editing it"
    );
}

#[test]
fn every_decision_lands_on_an_index_no_terminal_theme_redefines() {
    let source = fs::read_to_string(root().join(TOKENS)).expect("design/tokens.toml is readable");
    let decisions = colours(&source);
    assert!(
        !decisions.is_empty(),
        "no decisions, so nothing below is checked"
    );
    for d in decisions {
        assert!(
            (16..=255).contains(&d.indexed),
            "{} resolves to index {}, one of the ANSI slots a terminal theme redefines",
            d.name,
            d.indexed
        );
    }
}

#[test]
fn a_glyph_decision_becomes_a_constant_with_its_three_forms() {
    let module = render(FIXTURE);

    assert!(
        module.contains(
            "pub const GLYPH_STATUS_RUN: Glyph = Glyph {\n    \
             name: \"status-run\",\n    \
             nerd: \"\\u{25c9}\",\n    \
             unicode: \"\\u{25cf}\",\n    \
             ascii: \"*\",\n    \
             sequence: false,\n\
             };"
        ),
        "{module}"
    );
    assert!(module.contains("/// U+25C9, U+25CF, or `*`."), "{module}");
    assert!(
        !module.contains("FISHEYE"),
        "an option became a constant: {module}"
    );
}

#[test]
fn a_sequence_carries_its_frames_in_each_of_the_three_forms() {
    let module = render(&format!("{FIXTURE}{SPINNER}"));

    assert!(
        module.contains(
            "nerd: \"\\u{25d0}\\u{25d3}\",\n    \
             unicode: \"\\u{280b}\\u{2819}\",\n    \
             ascii: \"|/-\\\\\",\n    \
             sequence: true,"
        ),
        "{module}"
    );
}

#[test]
#[should_panic(expected = "glyph status-run has no nerd form")]
fn a_glyph_decision_with_no_icon_font_form_is_refused() {
    render(&FIXTURE.replace("nerd       = \"\\U000025C9\"\n", ""));
}

#[test]
#[should_panic(expected = "glyph status-run has no ascii form")]
fn a_glyph_decision_with_no_ascii_form_is_refused() {
    render(&FIXTURE.replace("ascii      = \"*\"\n", ""));
}

#[test]
#[should_panic(
    expected = "glyph status-run has nerd \"◉◉\", more than one cell, and is not a sequence"
)]
fn an_icon_font_form_of_more_than_one_cell_is_refused_unless_it_is_a_sequence() {
    render(&FIXTURE.replace(
        "nerd       = \"\\U000025C9\"\n",
        "nerd       = \"\\U000025C9\\U000025C9\"\n",
    ));
}

#[test]
#[should_panic(
    expected = "glyph spinner draws '\\u{3000}' in its unicode form, which is not one cell"
)]
fn a_frame_wider_than_one_cell_is_refused() {
    render(&format!(
        "{FIXTURE}{}",
        SPINNER.replace("\\U00002819", "\\U00003000")
    ));
}

struct Colour {
    name: String,
    rgb: String,
    indexed: i64,
    references: String,
}

struct GlyphDecision {
    name: String,
    nerd: Option<String>,
    unicode: Option<String>,
    ascii: Option<String>,
    sequence: bool,
}

fn decisions(source: &str, table: &str) -> Vec<toml::Table> {
    let set: toml::Table = source
        .parse()
        .unwrap_or_else(|error| panic!("{TOKENS}: {error}"));
    set.get(table)
        .and_then(|entries| entries.as_array())
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.as_table())
        .filter(|entry| entry["tier"].as_str() == Some("decision"))
        .cloned()
        .collect()
}

fn colours(source: &str) -> Vec<Colour> {
    decisions(source, "token")
        .into_iter()
        .map(|t| Colour {
            name: t["name"].as_str().unwrap().to_string(),
            rgb: t["rgb"].as_str().unwrap().to_string(),
            indexed: t["indexed"].as_integer().unwrap(),
            references: t
                .get("references")
                .and_then(|r| r.as_str())
                .unwrap_or_default()
                .to_string(),
        })
        .collect()
}

fn glyphs(source: &str) -> Vec<GlyphDecision> {
    let form = |t: &toml::Table, key: &str| t.get(key).and_then(|f| f.as_str()).map(String::from);
    decisions(source, "glyph")
        .into_iter()
        .map(|t| GlyphDecision {
            name: t["name"].as_str().unwrap().to_string(),
            nerd: form(&t, "nerd"),
            unicode: form(&t, "unicode"),
            ascii: form(&t, "ascii"),
            sequence: t.get("sequence").and_then(|s| s.as_bool()).unwrap_or(false),
        })
        .collect()
}

fn render(source: &str) -> String {
    let mut out = String::from(
        "// Generated from design/tokens.toml by tests/tokens.rs. Do not edit:\n\
         // `UPDATE_TOKENS=1 cargo test --test tokens` regenerates it, and CI fails when it drifts.\n\
         //\n\
         // One xterm-256 index per colour decision, and one glyph per glyph decision\n\
         // with its three forms. Options are not emitted, because a surface names\n\
         // where a colour or a mark applies, never the hue or the icon itself.\n\
         \n\
         // Every decision is emitted, including the terminal's own foreground and ground,\n\
         // which nothing paints.\n\
         #![allow(dead_code)]\n\
         \n\
         use super::theme::Glyph;\n\
         \n",
    );
    for d in colours(source) {
        out.push_str(&format!(
            "pub const {}: u8 = {}; // {}, {}\n",
            const_name(&d.name),
            d.indexed,
            d.rgb,
            d.references
        ));
    }
    for g in glyphs(source) {
        let nerd = form(&g, "nerd", g.nerd.as_deref());
        let unicode = form(&g, "unicode", g.unicode.as_deref());
        let ascii = form(&g, "ascii", g.ascii.as_deref());
        assert!(
            ascii.is_ascii(),
            "{TOKENS}: glyph {} has ascii {ascii:?}, which is not ASCII",
            g.name
        );
        cells(&g, "nerd", nerd);
        cells(&g, "unicode", unicode);
        cells(&g, "ascii", ascii);
        out.push_str(&format!(
            "\n/// {}, {}, or `{ascii}`.\n\
             pub const GLYPH_{}: Glyph = Glyph {{\n    \
             name: \"{}\",\n    \
             nerd: \"{}\",\n    \
             unicode: \"{}\",\n    \
             ascii: {ascii:?},\n    \
             sequence: {},\n\
             }};\n",
            codepoints(nerd),
            codepoints(unicode),
            const_name(&g.name),
            g.name,
            escaped(nerd),
            escaped(unicode),
            g.sequence,
        ));
    }
    out
}

fn const_name(kebab: &str) -> String {
    kebab.to_uppercase().replace('-', "_")
}

fn form<'a>(g: &GlyphDecision, which: &str, value: Option<&'a str>) -> &'a str {
    value
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("{TOKENS}: glyph {} has no {which} form", g.name))
}

/// Refuses `form` unless it is one cell, or, for a sequence, two frames or
/// more of one cell each.
fn cells(g: &GlyphDecision, which: &str, form: &str) {
    let frames: Vec<char> = form.chars().collect();
    if let Some(frame) = frames
        .iter()
        .find(|frame| Span::raw(frame.to_string()).width() != 1)
    {
        panic!(
            "{TOKENS}: glyph {} draws {frame:?} in its {which} form, which is not one cell",
            g.name
        );
    }
    match (g.sequence, frames.len()) {
        (false, 1) | (true, 2..) => {}
        (false, _) => panic!(
            "{TOKENS}: glyph {} has {which} {form:?}, more than one cell, and is not a sequence",
            g.name
        ),
        (true, _) => panic!(
            "{TOKENS}: glyph {} is a sequence with one {which} frame",
            g.name
        ),
    }
}

/// `form` as its codepoints, `U+XXXX` each, for the constant's comment.
fn codepoints(form: &str) -> String {
    form.chars()
        .map(|c| format!("U+{:04X}", u32::from(c)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `form` as `\u{...}` escapes, so the module reads in any font.
fn escaped(form: &str) -> String {
    form.chars()
        .map(|c| format!("\\u{{{:04x}}}", u32::from(c)))
        .collect()
}

const FIXTURE: &str = r##"
[meta]
generator = "tokens.rb"

[[token]]
name       = "periwinkle"
tier       = "option"
rgb        = "#8787ff"
indexed    = 105

[[token]]
name       = "accent"
tier       = "decision"
rgb        = "#8787ff"
indexed    = 105
references = "periwinkle"

[[glyph]]
name       = "fisheye"
tier       = "option"
nerd       = "\U000025C9"

[[glyph]]
name       = "status-run"
tier       = "decision"
references = "fisheye"
nerd       = "\U000025C9"
unicode    = "\U000025CF"
ascii      = "*"
"##;

const SPINNER: &str = r##"
[[glyph]]
name       = "spinner"
tier       = "decision"
sequence   = true
nerd       = "\U000025D0\U000025D3"
unicode    = "\U0000280B\U00002819"
ascii      = "|/-\\"
"##;
