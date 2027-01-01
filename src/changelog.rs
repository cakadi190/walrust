//! What changed in each version, as told in the releases on GitHub (in English), and for
//! the first two in the history of the code. It comes with the program, so it can be read
//! without a connection. Add each new version on top of `assets/changelog.md`.

const ALL: &str = include_str!("../assets/changelog.md");

/// How a line of a version is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Heading,
    Point,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Version {
    pub version: &'static str,
    pub date: &'static str,
    /// One for each line, without its Markdown mark for a heading or a point of a list: the
    /// window draws those itself. What is left is Markdown, in bold for a heading.
    pub blocks: Vec<(Kind, String)>,
}

fn block(line: &str) -> (Kind, String) {
    if let Some(heading) = line.strip_prefix("### ") {
        (Kind::Heading, format!("**{heading}**"))
    } else if let Some(point) = line.strip_prefix("- ") {
        (Kind::Point, point.into())
    } else {
        (Kind::Text, line.into())
    }
}

/// The notes of a release on GitHub, as [`Version::blocks`]. A table becomes a list, since
/// the window cannot draw one: the first cell of a row, then the others.
pub fn notes(text: &str) -> Vec<(Kind, String)> {
    let mut found = vec![];
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        // The row above the dashes only names the columns.
        let names = lines.peek().is_some_and(|next| rule(next));
        if line.is_empty() || rule(line) || (line.starts_with('|') && names) {
            continue;
        }
        if let Some(row) = line.strip_prefix('|') {
            let mut cells = row.trim_end_matches('|').split('|').map(str::trim);
            let first = cells.next().unwrap_or_default();
            let others = cells.collect::<Vec<_>>().join(", ");
            found.push((Kind::Point, format!("{first}: {others}")));
        } else if line.starts_with('#') {
            let heading = line.trim_start_matches('#').trim();
            found.push((Kind::Heading, format!("**{heading}**")));
        } else if let Some(point) = line.strip_prefix("* ") {
            found.push((Kind::Point, point.into()));
        } else {
            found.push(block(line));
        }
    }
    found
}

/// The line of dashes below the head of a table.
fn rule(line: &str) -> bool {
    line.starts_with('|') && line.chars().all(|c| "|-: ".contains(c))
}

/// The newest one first.
pub fn all() -> Vec<Version> {
    let parts = ALL
        .split("\n## ")
        .map(|part| part.trim_start_matches("## "));
    parts
        .filter_map(|part| {
            let (head, rest) = part.split_once('\n')?;
            // Under Windows git may end lines in its way.
            let (version, date) = head.trim_end().split_once(' ')?;
            let lines = rest.lines().map(str::trim).filter(|line| !line.is_empty());
            Some(Version {
                version,
                date,
                blocks: lines.map(block).collect(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::StyledText;

    #[test]
    fn release_notes_show_no_marks_of_their_tables() {
        let found = notes(
            "## New\r\n- A [site](https://example.org).\n\n| File | For |\n|---|---|\n| `a.deb` | Debian |\n* Last",
        );
        assert_eq!(
            found,
            [
                (Kind::Heading, "**New**".into()),
                (Kind::Point, "A [site](https://example.org).".into()),
                (Kind::Point, "`a.deb`: Debian".into()),
                (Kind::Point, "Last".into()),
            ]
        );
        for (_, line) in found {
            assert!(StyledText::from_markdown(&line).is_ok(), "{line}");
        }
    }

    #[test]
    fn every_version_is_told_in_words_the_window_can_draw() {
        let all = all();
        assert_eq!(all.last().map(|v| v.version), Some("0.1.0"));
        assert!(all.iter().any(|v| v.version == env!("CARGO_PKG_VERSION")));
        for version in all {
            assert_eq!(version.date.len(), 10, "{}", version.version);
            assert!(!version.blocks.is_empty(), "{}", version.version);
            for (_, line) in version.blocks {
                assert!(StyledText::from_markdown(&line).is_ok(), "{line}");
            }
        }
    }
}
