//! Release notes compiled into the app for Settings → About.
//!
//! `CHANGELOG.md` is embedded with `include_str!`, so the Changelog page
//! works without a network request or a Markdown crate. The parser keeps the
//! small subset of Markdown the changelog uses: version headings, `###`
//! section headings, bullet points and paragraphs. Bold markers are stripped
//! and links are shown by their text.

/// The changelog built into the app.
pub const CHANGELOG_TEXT: &str = include_str!("../CHANGELOG.md");

/// How one line of the changelog should be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangelogLineKind {
    /// A subsection heading such as `New` or `Improved`.
    Heading,
    /// A bullet point.
    Bullet,
    /// A plain paragraph.
    Paragraph,
    /// A version heading, with its release date.
    Version,
}

impl ChangelogLineKind {
    /// The integer written to the Slint model in `ChangelogLineData`.
    pub const fn index(self) -> i32 {
        match self {
            Self::Heading => 0,
            Self::Bullet => 1,
            Self::Paragraph => 2,
            Self::Version => 3,
        }
    }
}

/// One rendered line of the changelog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogLine {
    pub kind: ChangelogLineKind,
    pub text: String,
}

/// One version section of the changelog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogSection {
    /// The version label, for example `0.4.0` or `Unreleased`.
    pub version: String,
    /// The release date from the heading, when there is one.
    pub date: Option<String>,
    /// Headings, bullets and paragraphs in file order.
    pub lines: Vec<ChangelogLine>,
}

/// One row of the Changelog page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogRow {
    pub kind: ChangelogLineKind,
    pub text: String,
    /// The release date on a version heading, otherwise empty.
    pub date: String,
}

/// Every version's release notes as one list, in file order (newest first).
///
/// Each version starts with a [`ChangelogLineKind::Version`] row. An empty
/// `[Unreleased]` and the `Download` groups are left out by the parser.
pub fn changelog_rows(text: &str) -> Vec<ChangelogRow> {
    let mut rows = Vec::new();
    for section in parse_changelog(text) {
        rows.push(ChangelogRow {
            text: if section
                .version
                .starts_with(|first: char| first.is_ascii_digit())
            {
                format!("Version {}", section.version)
            } else {
                section.version
            },
            kind: ChangelogLineKind::Version,
            date: section
                .date
                .as_deref()
                .and_then(format_release_date)
                .unwrap_or_default(),
        });
        rows.extend(section.lines.into_iter().map(|line| ChangelogRow {
            kind: line.kind,
            text: line.text,
            date: String::new(),
        }));
    }
    rows
}

/// Turn a `YYYY-MM-DD` changelog date into `16 Dec 2026`.
fn format_release_date(date: &str) -> Option<String> {
    let mut parts = date.trim().split('-');
    let year = parts.next()?;
    let month = parts.next()?;
    let day = parts.next()?;
    if parts.next().is_some() || year.len() != 4 {
        return None;
    }
    let year: u32 = year.parse().ok()?;
    let month: u32 = month.parse().ok()?;
    let day: u32 = day.parse().ok()?;
    if !(1..=31).contains(&day) {
        return None;
    }
    let month = short_month_name(month)?;
    Some(format!("{day} {month} {year}"))
}

/// The short English month name used in changelog dates.
fn short_month_name(month: u32) -> Option<&'static str> {
    Some(match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => return None,
    })
}

/// Parse the changelog's version sections.
///
/// The title and introduction before the first `##` heading are skipped. A
/// section with no content is left out, including an empty `[Unreleased]`.
/// The `Download` subsection is skipped because it describes files on the
/// release page, not something shown inside the app.
pub fn parse_changelog(text: &str) -> Vec<ChangelogSection> {
    let mut sections = Vec::new();
    let mut current: Option<ChangelogSection> = None;
    let mut skip_download = false;

    for raw in text.lines() {
        let line = raw.trim();
        if let Some(heading) = line.strip_prefix("## ") {
            if let Some(section) = current.take() {
                push_section(&mut sections, section);
            }
            skip_download = false;
            current = parse_section_heading(heading).map(|(version, date)| ChangelogSection {
                version,
                date,
                lines: Vec::new(),
            });
        } else if let Some(section) = current.as_mut() {
            if let Some(heading) = line.strip_prefix("### ") {
                if heading.trim().eq_ignore_ascii_case("Download") {
                    skip_download = true;
                    continue;
                }
                skip_download = false;
                let heading = clean_inline(heading);
                if !heading.is_empty() {
                    section.lines.push(ChangelogLine {
                        kind: ChangelogLineKind::Heading,
                        text: heading,
                    });
                }
            } else if skip_download {
                continue;
            } else if let Some(bullet) = bullet_text(line) {
                let bullet = clean_inline(bullet);
                if !bullet.is_empty() {
                    section.lines.push(ChangelogLine {
                        kind: ChangelogLineKind::Bullet,
                        text: bullet,
                    });
                }
            } else if !line.is_empty() {
                let paragraph = clean_inline(line);
                if !paragraph.is_empty() {
                    section.lines.push(ChangelogLine {
                        kind: ChangelogLineKind::Paragraph,
                        text: paragraph,
                    });
                }
            }
        }
    }

    if let Some(section) = current.take() {
        push_section(&mut sections, section);
    }
    sections
}

/// Keep a section only when it has something to show.
fn push_section(sections: &mut Vec<ChangelogSection>, section: ChangelogSection) {
    if !section.lines.is_empty() {
        sections.push(section);
    }
}

/// Read `[version] - date`, `[version]` or a plain `version - date` heading.
fn parse_section_heading(heading: &str) -> Option<(String, Option<String>)> {
    let heading = heading.trim();
    let (version, rest) = if let Some(inner) = heading.strip_prefix('[') {
        let (version, rest) = inner.split_once(']')?;
        (version.trim(), rest.trim())
    } else {
        let mut parts = heading.splitn(2, char::is_whitespace);
        let version = parts.next()?.trim();
        (version, parts.next().unwrap_or("").trim())
    };
    if version.is_empty() {
        return None;
    }
    let date = rest
        .strip_prefix('-')
        .map(str::trim)
        .filter(|date| !date.is_empty())
        .map(str::to_owned);
    Some((version.to_owned(), date))
}

/// The text after a Markdown bullet marker, if the line is a bullet.
fn bullet_text(line: &str) -> Option<&str> {
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("• "))
}

/// Strip inline Markdown markers and turn links into their label text.
fn clean_inline(text: &str) -> String {
    let text = replace_links(text);
    let text = replace_symbols(&text.replace("**", "").replace('`', ""));
    text.trim().to_owned()
}

/// Replace symbols the UI font cannot draw with readable words.
fn replace_symbols(text: &str) -> String {
    text.replace('\u{2699}', "gear").replace('\u{fe0f}', "")
}

/// Replace `[label](url)` with `label`, leaving anything else untouched.
fn replace_links(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        result.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close_label) = after_open.find(']') else {
            result.push('[');
            rest = after_open;
            continue;
        };
        let label = &after_open[..close_label];
        let after_label = &after_open[close_label + 1..];
        if let Some(after_paren) = after_label.strip_prefix('(')
            && let Some(close_url) = after_paren.find(')')
        {
            result.push_str(label);
            rest = &after_paren[close_url + 1..];
            continue;
        }
        result.push('[');
        rest = after_open;
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: ChangelogLineKind, text: &str) -> ChangelogLine {
        ChangelogLine {
            kind,
            text: text.to_owned(),
        }
    }

    const NOTES: &str = "\
# What's new in Lumenix

Intro paragraph that is not part of a release.

## [Unreleased]

## [1.2.0] - 2026-12-16

### New

- **Feature one:** it does a [thing](https://example.com/thing) well.
- Plain **bold** and `code` bullet.

### Improved

A paragraph with a [link](https://example.com) and **bold** text.

### Download

Get **`lumenix_1.2.0_x64-setup.exe`** or the `.msi` below.

## [1.1.0] - 2026-01-02

### Fixed

- Older fix.

### Good to know

- Older note.
";

    #[test]
    fn changelog_parses_sections_bullets_and_inline_markers() {
        let sections = parse_changelog(NOTES);

        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].version, "1.2.0");
        assert_eq!(sections[0].date.as_deref(), Some("2026-12-16"));
        assert_eq!(
            sections[0].lines,
            vec![
                line(ChangelogLineKind::Heading, "New"),
                line(
                    ChangelogLineKind::Bullet,
                    "Feature one: it does a thing well."
                ),
                line(ChangelogLineKind::Bullet, "Plain bold and code bullet."),
                line(ChangelogLineKind::Heading, "Improved"),
                line(
                    ChangelogLineKind::Paragraph,
                    "A paragraph with a link and bold text."
                ),
            ]
        );
        assert!(
            !sections[0]
                .lines
                .iter()
                .any(|line| line.text.contains('*') || line.text.contains("https://"))
        );
        assert!(
            !sections[0]
                .lines
                .iter()
                .any(|line| line.text == "Download" || line.text.contains("below"))
        );

        assert_eq!(sections[1].version, "1.1.0");
        assert_eq!(sections[1].date.as_deref(), Some("2026-01-02"));
        assert_eq!(
            sections[1].lines,
            vec![
                line(ChangelogLineKind::Heading, "Fixed"),
                line(ChangelogLineKind::Bullet, "Older fix."),
                line(ChangelogLineKind::Heading, "Good to know"),
                line(ChangelogLineKind::Bullet, "Older note."),
            ]
        );
    }

    #[test]
    fn every_version_is_listed_newest_first_with_its_notes() {
        let rows = changelog_rows(NOTES);
        let versions = rows
            .iter()
            .filter(|row| row.kind == ChangelogLineKind::Version)
            .map(|row| (row.text.as_str(), row.date.as_str()))
            .collect::<Vec<_>>();

        // The empty Unreleased section is left out.
        assert_eq!(
            versions,
            vec![
                ("Version 1.2.0", "16 Dec 2026"),
                ("Version 1.1.0", "2 Jan 2026"),
            ]
        );
        assert_eq!(rows[0].kind, ChangelogLineKind::Version);
        assert_eq!(rows[1].text, "New");
        assert_eq!(rows[2].text, "Feature one: it does a thing well.");
        assert_eq!(
            rows.last().map(|row| row.text.as_str()),
            Some("Older note.")
        );
        assert!(
            rows.iter()
                .all(|row| row.text != "Download" && !row.text.contains("setup.exe"))
        );
        assert!(changelog_rows("# Lumenix changelog\n\n## [Unreleased]\n").is_empty());
    }

    #[test]
    fn missing_and_invalid_dates_stay_empty() {
        let undated = changelog_rows("## [Unreleased]\n\n### Improved\n\n- Soon.\n");
        assert_eq!(undated[0].text, "Unreleased");
        assert_eq!(undated[0].date, "");

        let invalid = changelog_rows("## [1.0.0] - 2026-13-01\n\n- Note.\n");
        assert_eq!(invalid[0].text, "Version 1.0.0");
        assert_eq!(invalid[0].date, "");
    }

    #[test]
    fn the_embedded_changelog_shows_every_version() {
        let headings = CHANGELOG_TEXT
            .lines()
            .filter(|line| line.starts_with("## [") && !line.contains("Unreleased"))
            .count();
        let versions = changelog_rows(CHANGELOG_TEXT)
            .into_iter()
            .filter(|row| row.kind == ChangelogLineKind::Version && !row.date.is_empty())
            .count();

        assert!(headings >= 6);
        assert_eq!(versions, headings);
    }

    #[test]
    fn a_non_empty_unreleased_section_is_shown() {
        let text = "\
## [Unreleased]

### Improved

- **Soon:** a change that is not released yet.

## [0.4.0] - 2026-12-16

- Released note.
";
        let sections = parse_changelog(text);

        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].version, "Unreleased");
        assert_eq!(sections[0].date, None);
        assert_eq!(
            sections[0].lines,
            vec![
                line(ChangelogLineKind::Heading, "Improved"),
                line(
                    ChangelogLineKind::Bullet,
                    "Soon: a change that is not released yet."
                ),
            ]
        );
    }

    #[test]
    fn symbols_the_ui_font_cannot_draw_become_words() {
        let text = "\
## [1.0.0] - 2026-12-16

### Improved

- Open it with the \u{2699} button in the flyout.
";
        let lines = parse_changelog(text).remove(0).lines;

        assert_eq!(
            lines,
            vec![
                line(ChangelogLineKind::Heading, "Improved"),
                line(
                    ChangelogLineKind::Bullet,
                    "Open it with the gear button in the flyout."
                ),
            ]
        );
        assert!(lines.iter().all(|line| !line.text.contains('\u{2699}')));
    }

    #[test]
    fn the_embedded_changelog_has_readable_release_notes() {
        let sections = parse_changelog(CHANGELOG_TEXT);

        assert!(!sections.is_empty());
        assert!(sections.iter().any(|section| section.version == "1.0.0"));
        for section in &sections {
            for line in &section.lines {
                assert!(!line.text.contains("**"), "unclean line: {}", line.text);
                assert!(
                    line.text != "Download"
                        && !line.text.contains("setup.exe")
                        && !line.text.contains('\u{2699}'),
                    "unexpected line: {}",
                    line.text
                );
            }
        }
        assert!(
            sections
                .iter()
                .flat_map(|section| &section.lines)
                .any(|line| line.text.contains("gear button in the flyout"))
        );
        assert_eq!(
            ChangelogLineKind::Heading.index(),
            0,
            "the Slint model kind must stay in step"
        );
        assert_eq!(ChangelogLineKind::Bullet.index(), 1);
        assert_eq!(ChangelogLineKind::Paragraph.index(), 2);
        assert_eq!(ChangelogLineKind::Version.index(), 3);
    }
}
