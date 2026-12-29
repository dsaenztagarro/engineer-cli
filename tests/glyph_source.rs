//! Every glyph the design system names is spelled in exactly one module, the
//! one generated from its token set, and read from there.
//!
//! A glyph spelled anywhere else is a second place the design decision is
//! made, and it draws one form whatever form the terminal takes: a multi-byte
//! character where the locale asked for ASCII shows as noise, and an icon on a
//! terminal whose font has none shows as a box.
//! The guard reads the glyph decisions from `design/tokens.toml` and scans
//! every source file but the generated module for the icon-font and Unicode
//! forms of each, as itself or as a `\u{...}` escape; a form that is plain
//! ASCII is ordinary text everywhere and is not scanned. Comment lines are
//! not scanned, since a comment names a glyph without drawing it.
//! The two punctuation decisions, the dash and the ellipsis, are copy: the
//! same sentence is printed to a pipe, whose form never changes, so they stay
//! as written, and a widget that draws either as a mark reads it from the
//! palette.
//! Whatever the token set decides, no private-use codepoint, the home of an
//! icon font's characters in the basic plane and in the supplementary one,
//! is spelled outside the generated module.
//!
//! Two spellings are allowed by name, since the character is also the Unicode
//! form of a decision it does not mean: the pointer before a list's chosen
//! row, which has no decision in the token set yet, and the half block that
//! ends a progress bar, which is structure.

use std::fs;
use std::path::{Path, PathBuf};

const GENERATED: &str = "src/ui/tokens.rs";
const TOKENS: &str = "design/tokens.toml";
const COPY: [&str; 2] = ["punct-dash", "punct-ellipsis"];

/// The declarations allowed to spell a decision's mark: the file, the start of
/// the line, and the decision it excuses.
const ALLOWED: [(&str, &str, &str); 2] = [
    (
        "src/ui/marks.rs",
        "pub const CHOICE_POINTER: &str =",
        "ribbon-close",
    ),
    ("src/ui/widgets.rs", "4 => \"\u{258c}\",", "ribbon-close"),
];

struct Decision {
    name: String,
    spellings: Vec<String>,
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

/// `form` as each of its characters, and as the escapes that spell each.
fn spellings(form: &str) -> Vec<String> {
    let mut spelled = Vec::new();
    for c in form.chars() {
        let hex = format!("{:x}", u32::from(c));
        spelled.push(c.to_string());
        spelled.push(format!("\\u{{{hex}}}"));
        spelled.push(format!("\\u{{{}}}", hex.to_uppercase()));
    }
    spelled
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
                .flat_map(spellings)
                .collect(),
        })
        .collect()
}

fn private_use(c: char) -> bool {
    matches!(u32::from(c), 0xE000..=0xF8FF | 0xF0000..)
}

fn private_use_escape(code: &str) -> bool {
    let mut rest = code;
    while let Some(start) = rest.find("\\u{") {
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        if u32::from_str_radix(&rest[start + 3..start + end], 16)
            .ok()
            .and_then(char::from_u32)
            .is_some_and(private_use)
        {
            return true;
        }
        rest = &rest[start + end..];
    }
    false
}

/// The line numbers of `text` that spell a decision's mark, with its name,
/// comments left out and `allowed` declarations excused.
fn spelled(text: &str, decisions: &[Decision], allowed: &[(&str, &str)]) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        for decision in decisions {
            let excused = allowed
                .iter()
                .any(|(declaration, name)| code.starts_with(declaration) && *name == decision.name);
            if !excused
                && decision
                    .spellings
                    .iter()
                    .any(|spelling| code.contains(spelling.as_str()))
            {
                found.push((number + 1, decision.name.clone()));
            }
        }
        if code.chars().any(private_use) || private_use_escape(code) {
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
        let allowed: Vec<(&str, &str)> = ALLOWED
            .iter()
            .filter(|(path, ..)| *path == relative)
            .map(|(_, declaration, name)| (*declaration, *name))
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
    for text in [
        as_itself,
        as_escape,
        as_capital,
        as_icon,
        as_basic_plane_icon,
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
    let allowed = [("pub const CHOICE_POINTER: &str =", "ribbon-close")];
    assert!(spelled(pointer, &decisions, &allowed).is_empty());
    assert!(!spelled("let mark = \"\u{258c}\";", &decisions, &allowed).is_empty());
}
