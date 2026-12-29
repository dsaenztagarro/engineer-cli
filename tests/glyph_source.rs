//! Every glyph the design system names is spelled in exactly one module, the
//! one generated from its token set, and read from there.
//!
//! A glyph spelled anywhere else is a second place the design decision is
//! made, and it draws one form whatever form the terminal takes: a multi-byte
//! character where the locale asked for ASCII shows as noise, and an icon on a
//! terminal whose font has none shows as a box.
//! The guard reads the glyph decisions from `design/tokens.toml` and scans
//! every source file but the generated module for the icon-font and Unicode
//! forms of each, as itself or as a `\u{...}` escape in any case and with
//! any leading zeros; a form that is plain ASCII is ordinary text everywhere
//! and is not scanned. Comment lines are not scanned, since a comment names a
//! glyph without drawing it.
//! The two punctuation decisions, the dash and the ellipsis, are copy: the
//! same sentence is printed to a pipe, where a script reads it as it always
//! has, so they stay as written, and a widget that draws either as a mark
//! reads it from the palette.
//! A pipe gets the Unicode form, except ASCII where ASCII is declared or the
//! locale is not UTF-8; the icon-font form never reaches a pipe.
//! Whatever the token set decides, no private-use codepoint, the home of an
//! icon font's characters in the basic plane and in the supplementary one,
//! is spelled outside the generated module.
//!
//! The shared layer's selection and cursor marks have one form each, so the
//! token set carries no decision for them: each is guarded like a decision
//! and spelled once, in the marks module.
//!
//! The allowed spellings are named: the selection and cursor declarations,
//! which the shared layer gives one form, and the partial blocks that end a
//! progress bar, which are structure and share a character with a mark.

use std::fs;
use std::path::{Path, PathBuf};

const GENERATED: &str = "src/ui/tokens.rs";
const TOKENS: &str = "design/tokens.toml";
const COPY: [&str; 2] = ["punct-dash", "punct-ellipsis"];

/// The shared layer's marks that have one form, with no decision in the set.
const ONE_FORM: [(&str, char); 2] = [("select", '\u{258c}'), ("cursor", '\u{258a}')];

/// The declarations allowed to spell a mark: the file, the start of the line,
/// and the marks it excuses.
const ALLOWED: [(&str, &str, &[&str]); 4] = [
    (
        "src/ui/marks.rs",
        "pub const CHOICE_POINTER: &str =",
        &["select", "ribbon-close"],
    ),
    ("src/ui/marks.rs", "pub const CURSOR: &str =", &["cursor"]),
    (
        "src/ui/widgets.rs",
        "4 => \"\u{258c}\",",
        &["select", "ribbon-close"],
    ),
    ("src/ui/widgets.rs", "6 => \"\u{258a}\",", &["cursor"]),
];

struct Decision {
    name: String,
    spellings: Vec<char>,
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// `code` with every `\u{...}` escape replaced by the character it spells,
/// whatever its case and leading zeros.
fn decoded(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(start) = rest.find("\\u{") {
        out.push_str(&rest[..start]);
        let escape = &rest[start..];
        let character = escape
            .find('}')
            .and_then(|end| Some((end, u32::from_str_radix(&escape[3..end], 16).ok()?)))
            .and_then(|(end, code)| Some((end, char::from_u32(code)?)));
        match character {
            Some((end, c)) => {
                out.push(c);
                rest = &escape[end + 1..];
            }
            None => {
                out.push_str("\\u{");
                rest = &escape[3..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn decisions() -> Vec<Decision> {
    let set: toml::Table = fs::read_to_string(root().join(TOKENS))
        .expect("design/tokens.toml is readable")
        .parse()
        .expect("design/tokens.toml parses");
    set["glyph"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry.as_table())
        .filter(|entry| entry["tier"].as_str() == Some("decision"))
        .filter(|entry| !COPY.contains(&entry["name"].as_str().unwrap()))
        .map(|entry| Decision {
            name: entry["name"].as_str().unwrap().to_owned(),
            spellings: ["nerd", "unicode"]
                .into_iter()
                .filter_map(|form| entry.get(form).and_then(|f| f.as_str()))
                .filter(|form| !form.is_ascii())
                .flat_map(str::chars)
                .collect(),
        })
        .chain(ONE_FORM.iter().map(|(name, mark)| Decision {
            name: (*name).to_owned(),
            spellings: vec![*mark],
        }))
        .collect()
}

fn private_use(c: char) -> bool {
    matches!(u32::from(c), 0xE000..=0xF8FF | 0xF0000..)
}

/// The line numbers of `text` that spell a decision's mark, with its name,
/// comments left out and `allowed` declarations excused.
fn spelled(
    text: &str,
    decisions: &[Decision],
    allowed: &[(&str, &[&str])],
) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        let drawn = decoded(code);
        for decision in decisions {
            let excused = allowed.iter().any(|(declaration, names)| {
                code.starts_with(declaration) && names.contains(&decision.name.as_str())
            });
            if !excused && decision.spellings.iter().any(|c| drawn.contains(*c)) {
                found.push((number + 1, decision.name.clone()));
            }
        }
        if drawn.chars().any(private_use) {
            found.push((number + 1, "a private-use codepoint".to_owned()));
        }
    }
    found
}

#[test]
fn every_glyph_the_design_system_names_is_read_from_the_generated_module() {
    let decisions = decisions();
    assert!(
        decisions.len() >= 20,
        "the guard found too few decisions to guard"
    );
    let mut files = Vec::new();
    sources(&root().join("src"), &mut files);
    files.retain(|file| file != &root().join(GENERATED));
    assert!(
        files.len() >= 50,
        "the guard found too few files to guard: {files:?}"
    );

    let mut outside = Vec::new();
    for file in &files {
        let relative = file.strip_prefix(root()).unwrap().to_string_lossy();
        let allowed: Vec<(&str, &[&str])> = ALLOWED
            .iter()
            .filter(|(path, ..)| *path == relative)
            .map(|(_, declaration, names)| (*declaration, *names))
            .collect();
        let text = fs::read_to_string(file).unwrap();
        for (number, name) in spelled(&text, &decisions, &allowed) {
            outside.push(format!("{relative}:{number}: {name}"));
        }
    }
    assert!(
        outside.is_empty(),
        "a glyph the token set names is spelled outside {GENERATED}:\n{}",
        outside.join("\n")
    );
}

#[test]
fn the_guard_finds_a_glyph_spelled_as_an_escape() {
    let decisions = decisions();
    let as_itself = "let mark = \"\u{25cf}\";";
    let as_escape = "let mark = \"\\u{25cf}\";";
    let as_capital = "let mark = \"\\u{25CF}\";";
    let as_icon = "let mark = \"\\u{f0765}\";";
    let as_basic_plane_icon = "let mark = \"\\u{e0b0}\";";
    let with_leading_zeros = "let mark = \"\\u{0025cf}\";";
    let in_mixed_case = "let mark = \"\\u{25Cf}\";";
    for text in [
        as_itself,
        as_escape,
        as_capital,
        as_icon,
        as_basic_plane_icon,
        with_leading_zeros,
        in_mixed_case,
    ] {
        assert!(
            !spelled(text, &decisions, &[]).is_empty(),
            "not found: {text}"
        );
    }
    assert!(spelled("// \u{25cf} in a comment", &decisions, &[]).is_empty());
    assert!(spelled("let dash = \"\u{2014}\u{2026}\";", &decisions, &[]).is_empty());
}

#[test]
fn a_private_use_codepoint_is_found_in_both_ranges_whatever_the_token_set_decides() {
    let decisions = decisions();
    for text in [
        "let a = \"\u{e000}\";",
        "let a = \"\u{f0000}\";",
        "let a = \"\\u{f8ff}\";",
        "let a = \"\\u{10ffff}\";",
    ] {
        assert!(
            !spelled(text, &decisions, &[]).is_empty(),
            "not found: {text}"
        );
    }
}

#[test]
fn an_allowed_declaration_excuses_only_its_own_decision() {
    let decisions = decisions();
    let pointer = "pub const CHOICE_POINTER: &str = \"\u{258c} \";";
    let names: &[&str] = &["select", "ribbon-close"];
    let allowed = [("pub const CHOICE_POINTER: &str =", names)];
    assert!(spelled(pointer, &decisions, &allowed).is_empty());
    assert!(!spelled("let mark = \"\u{258c}\";", &decisions, &allowed).is_empty());
}

#[test]
fn the_shared_layers_selection_and_cursor_marks_are_spelled_only_where_allowed() {
    let decisions = decisions();
    for text in [
        "let pointer = \"\u{258c} \";",
        "let caret = \"\u{258a}\";",
        "let caret = \"\\u{258A}\";",
    ] {
        assert!(
            !spelled(text, &decisions, &[]).is_empty(),
            "not found: {text}"
        );
    }
}

#[test]
fn no_input_draws_its_cursor_as_an_underscore_after_its_text() {
    let mut files = Vec::new();
    sources(&root().join("src"), &mut files);
    let mut found = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).unwrap();
        for (number, line) in text.lines().enumerate() {
            if !line.trim_start().starts_with("//") && line.contains("}_\"") {
                found.push(format!("{}:{}", file.display(), number + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "text followed by an underscore, where the cursor mark goes:\n{}",
        found.join("\n")
    );
}
