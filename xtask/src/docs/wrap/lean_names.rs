// SPDX-License-Identifier: AGPL-3.0-only
//! Finds where each Lean declaration of `erpcraft-spec` is defined, for the blueprint's links.
//!
//! The Lean files are read as text, not elaborated: a declaration is a line whose first word,
//! after any attributes and modifiers, is a declaration keyword (`def`, `theorem`,
//! `structure`, ...), and its full name is the open namespaces plus its own name. Comments are
//! blanked first, so a `def` written in a doc comment is not mistaken for one. A name this does
//! not find simply stays unlinked: the blueprint's own name check
//! (`docs/blueprint/CheckDecls.lean`) is what proves the names exist.

use std::collections::BTreeMap;
use std::path::Path;

use super::files::{files_under_except, read_text, slashed};
use super::scan::{Cursor, is_space};
use crate::error::XtaskError;

const SPEC_FOLDER: &str = "erpcraft-spec";
/// Lake's build folder, which holds the Lean files of other packages.
const LAKE_FOLDER: &str = ".lake";
const SOURCE_URL: &str = "https://github.com/lipian-labs/erpcraft/blob/develop/";
const MODIFIERS: [&str; 6] =
    ["private", "protected", "noncomputable", "partial", "unsafe", "nonrec"];
const KEYWORDS: [&str; 10] = [
    "def",
    "theorem",
    "lemma",
    "abbrev",
    "structure",
    "class",
    "inductive",
    "instance",
    "axiom",
    "opaque",
];
/// The name a declaration starts with to stand outside the open namespaces.
const ROOT: &str = "_root_.";

/// Each declaration's full name, with the address of its line on GitHub.
pub(super) type LeanSources = BTreeMap<String, String>;

/// Maps each declaration name in `erpcraft-spec`, under the repository at `repo`, to its line
/// on GitHub. Of two declarations with one name, the first file's first one wins.
pub(super) fn lean_sources(repo: &Path) -> Result<LeanSources, XtaskError> {
    let mut sources = LeanSources::new();
    // Lake's cache is never opened: its files are not ours, and a stale link in it must not
    // stop the records from being written.
    for path in files_under_except(&repo.join(SPEC_FOLDER), ".lean", Some(LAKE_FOLDER))? {
        let file = slashed(&path, repo);
        for (name, url) in declarations(&read_text(&path)?, &file) {
            sources.entry(name).or_insert(url);
        }
    }
    Ok(sources)
}

/// The full name and the address of each declaration in the Lean file `file` with this `text`.
fn declarations(text: &str, file: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    // The open namespaces' names, and none for an open section.
    let mut scopes: Vec<Option<&str>> = Vec::new();
    let blanked = without_comments(text);
    for (index, line) in blanked.split(is_line_end).enumerate() {
        match read_line(line) {
            Line::Namespace(name) => scopes.push(Some(name)),
            Line::Section => scopes.push(None),
            Line::End => {
                scopes.pop();
            }
            Line::Declaration(name) => {
                let number = index.saturating_add(1);
                found.push((full_name(&scopes, name), format!("{SOURCE_URL}{file}#L{number}")));
            }
            Line::Other => {}
        }
    }
    found
}

/// Where a line ends, as Python's `str.splitlines` has it (line ends in a file are all `\n`
/// once read, but a form feed and Unicode's separators end a line too).
fn is_line_end(character: char) -> bool {
    matches!(
        character,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// A declaration's name under the open namespaces.
fn full_name(scopes: &[Option<&str>], name: &str) -> String {
    if let Some(rooted) = name.strip_prefix(ROOT) {
        return rooted.to_owned();
    }
    let parts: Vec<&str> = scopes.iter().flatten().copied().chain([name]).collect();
    parts.join(".")
}

/// `text` with its Lean comments (nested `/- -/` blocks and `--` lines) replaced by spaces,
/// one for each character, keeping the line ends.
fn without_comments(text: &str) -> String {
    let mut blanked = String::with_capacity(text.len());
    let mut rest = text;
    let mut depth = 0_usize;
    while let Some(character) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("/-") {
            depth = depth.saturating_add(1);
            blanked.push_str("  ");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("-/").filter(|_| depth > 0) {
            depth = depth.saturating_sub(1);
            blanked.push_str("  ");
            rest = after;
        } else if depth == 0 && rest.starts_with("--") {
            let end = rest.find('\n').unwrap_or(rest.len());
            let (comment, after) = rest.split_at_checked(end).unwrap_or((rest, ""));
            blanked.extend(comment.chars().map(|_| ' '));
            rest = after;
        } else {
            blanked.push(if depth == 0 || character == '\n' { character } else { ' ' });
            rest = rest.strip_prefix(character).unwrap_or("");
        }
    }
    blanked
}

/// What a line of Lean does to the names.
#[derive(Debug, PartialEq)]
enum Line<'a> {
    /// `namespace Name`.
    Namespace(&'a str),
    /// `section`, named or not.
    Section,
    /// `end`, which closes the innermost namespace or section.
    End,
    /// A declaration of this name.
    Declaration(&'a str),
    /// Anything else.
    Other,
}

fn read_line(line: &str) -> Line<'_> {
    let Some(mut cursor) = Cursor::at(line, 0) else {
        return Line::Other;
    };
    cursor.space();
    if let Some(name) = namespace(cursor) {
        Line::Namespace(name)
    } else if section(cursor).is_some() {
        Line::Section
    } else if end(cursor).is_some() {
        Line::End
    } else if let Some(name) = declaration(cursor) {
        Line::Declaration(name)
    } else {
        Line::Other
    }
}

fn namespace(mut cursor: Cursor<'_>) -> Option<&str> {
    cursor.word("namespace")?;
    some_space(&mut cursor)?;
    Some(cursor.run(|character| !is_space(character))).filter(|name| !name.is_empty())
}

fn section(mut cursor: Cursor<'_>) -> Option<()> {
    if let Some(after) = after_word_and_space(cursor, &["noncomputable"]) {
        cursor = after;
    }
    cursor.word("section")?;
    word_ends(cursor)
}

fn end(mut cursor: Cursor<'_>) -> Option<()> {
    cursor.word("end")?;
    word_ends(cursor)
}

/// The name declared by a line that goes on, from `cursor`, with any attributes (`@[simp]`),
/// any modifiers, a declaration keyword and a name.
fn declaration(mut cursor: Cursor<'_>) -> Option<&str> {
    while cursor.word("@[").is_some() {
        cursor.run(|character| character != ']');
        cursor.word("]")?;
        cursor.space();
    }
    while let Some(after) = after_word_and_space(cursor, &MODIFIERS) {
        cursor = after;
    }
    let mut cursor = after_word_and_space(cursor, &KEYWORDS)?;
    let name = cursor.run(|character| !is_space(character) && !":({[".contains(character));
    Some(name).filter(|name| !name.is_empty())
}

/// The cursor after the first of `words` that the text goes on with and white space follows.
fn after_word_and_space<'a>(cursor: Cursor<'a>, words: &[&str]) -> Option<Cursor<'a>> {
    words.iter().find_map(|word| {
        let mut after = cursor;
        after.word(word)?;
        some_space(&mut after)?;
        Some(after)
    })
}

/// Steps over white space, which must be there.
fn some_space(cursor: &mut Cursor<'_>) -> Option<()> {
    (!cursor.run(is_space).is_empty()).then_some(())
}

/// Whether a word ends at `cursor`: no letter, digit or underscore follows.
fn word_ends(cursor: Cursor<'_>) -> Option<()> {
    let goes_on = cursor
        .rest()
        .starts_with(|character: char| character.is_alphanumeric() || character == '_');
    (!goes_on).then_some(())
}

#[cfg(test)]
mod tests {
    use super::super::files::testing::{scratch, write};
    use super::*;

    const FILE: &str = "\
/-- A posting: `def posting` is not declared here. -/
namespace ERPCraft
structure Posting where
  amount : Int
-- theorem commented : out
@[simp] theorem total_nil : total [] = 0 := rfl
namespace Journal.Inner
  private noncomputable def helper(x : Nat) := x
  def _root_.Outside.name := 1
end Journal.Inner
noncomputable section
instance : Inhabited Posting := ⟨⟨0⟩⟩
instance instPosting: Inhabited Posting := ⟨⟨0⟩⟩
end
/- block /- nested -/ def hidden := 1
still a comment -/ def after_comment := 2
end ERPCraft
abbrev Top := ERPCraft.Posting
endpoint
";

    #[test]
    fn declarations_get_their_namespaces_and_lines() {
        let found = declarations(FILE, "erpcraft-spec/K.lean");
        let names: Vec<(&str, &str)> = found
            .iter()
            .map(|(name, url)| (name.as_str(), url.rsplit_once('#').unwrap().1))
            .collect();
        assert_eq!(
            names,
            [
                ("ERPCraft.Posting", "L3"),
                ("ERPCraft.total_nil", "L6"),
                ("ERPCraft.Journal.Inner.helper", "L8"),
                ("Outside.name", "L9"),
                ("ERPCraft.instPosting", "L13"),
                ("ERPCraft.after_comment", "L16"),
                ("Top", "L18"),
            ]
        );
        let url = &found[0].1;
        assert_eq!(
            url,
            "https://github.com/lipian-labs/erpcraft/blob/develop/erpcraft-spec/K.lean#L3"
        );
    }

    #[test]
    fn lines_are_told_apart_by_their_first_words() {
        assert_eq!(read_line("  namespace A.B  -- x"), Line::Namespace("A.B"));
        assert_eq!(read_line("namespace"), Line::Other);
        assert_eq!(read_line("section Proofs"), Line::Section);
        assert_eq!(read_line("noncomputable  section"), Line::Section);
        assert_eq!(read_line("sections"), Line::Other);
        assert_eq!(read_line("end"), Line::End);
        assert_eq!(read_line("end_of"), Line::Other);
        assert_eq!(
            read_line("@[simp, norm_cast] protected lemma x_y' {a} : a"),
            Line::Declaration("x_y'")
        );
        assert_eq!(read_line("@[simp theorem broken"), Line::Other);
        assert_eq!(read_line("default := 1"), Line::Other);
        assert_eq!(read_line("def : x"), Line::Other);
    }

    #[test]
    fn comments_are_blanked_one_space_for_each_character() {
        assert_eq!(without_comments("a -- é\nb"), "a     \nb");
        assert_eq!(without_comments("a /- é\n-/ b -/"), "a     \n   b -/");
        assert_eq!(without_comments("x /-- /- y -/ -/ z"), "x                z");
    }

    #[test]
    fn the_first_declaration_of_a_name_wins_and_lake_is_left_out() {
        let repo = scratch("lean-names");
        write(&repo, "erpcraft-spec/A.lean", "def twice := 1\r\ndef twice := 2\r\n");
        write(&repo, "erpcraft-spec/B/C.lean", "def twice := 3\ntheorem other : True := trivial\n");
        write(&repo, "erpcraft-spec/.lake/packages/M.lean", "def hidden := 1\n");
        write(&repo, "erpcraft-spec/README.md", "def not_lean := 1\n");
        let sources = lean_sources(&repo).unwrap();
        let base = "https://github.com/lipian-labs/erpcraft/blob/develop/erpcraft-spec";
        assert_eq!(sources.len(), 2);
        assert_eq!(sources["twice"], format!("{base}/A.lean#L1"));
        assert_eq!(sources["other"], format!("{base}/B/C.lean#L2"));
        assert!(lean_sources(&repo.join("absent")).unwrap().is_empty());
        std::fs::remove_dir_all(&repo).unwrap();
    }
}
