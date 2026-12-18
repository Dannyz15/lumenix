//! Release notes compiled into the app for Settings → About.
//!
//! `CHANGELOG.md` is embedded with `include_str!`, so the What's new section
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
}

impl ChangelogLineKind {
    /// The integer written to the Slint model in `ChangelogLineData`.
    pub const fn index(self) -> i32 {
        match self {
            Self::Heading => 0,
            Self::Bullet => 1,
            Self::Paragraph => 2,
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

impl ChangelogSection {
    /// The heading shown above the section's lines.
    pub fn title(&self) -> String {
        match self.date.as_deref() {
            Some(date) if !date.is_empty() => format!("{} — {date}", self.version),
            _ => self.version.clone(),
        }
    }
}

/// The What's new view shown on Settings → About: one version at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogView {
    sections: Vec<ChangelogSection>,
    versions: Vec<String>,
    selected: i32,
}

impl ChangelogView {
    /// The embedded changelog, starting on `running_version`.
    pub fn new(running_version: &str) -> Self {
        Self::from_text(CHANGELOG_TEXT, running_version)
    }

    /// Build a view from changelog text, starting on `running_version`.
    ///
    /// The dropdown labels are the version numbers in file order (newest
    /// first). An empty `[Unreleased]` and the `Download` group are already
    /// left out by the parser.
    pub fn from_text(text: &str, running_version: &str) -> Self {
        let sections = parse_changelog(text);
        let versions = sections
            .iter()
            .map(|section| section.version.clone())
            .collect::<Vec<_>>();
        let selected = default_version_index(&sections, running_version);
        Self {
            sections,
            versions,
            selected,
        }
    }

    /// The dropdown labels, newest first, such as `1.0.0`.
    pub fn versions(&self) -> &[String] {
        &self.versions
    }

    /// Index of the shown version in [`Self::versions`], or -1 when empty.
    pub fn selected(&self) -> i32 {
        self.selected
    }

    /// Lines of the shown version, without its version heading.
    pub fn lines(&self) -> &[ChangelogLine] {
        match usize::try_from(self.selected)
            .ok()
            .and_then(|index| self.sections.get(index))
        {
            Some(section) => section.lines.as_slice(),
            None => &[],
        }
    }

    /// The shown version's release date, formatted for Settings → About.
    ///
    /// Returns `None` when the version has no date, such as `Unreleased`.
    pub fn release_date_text(&self) -> Option<String> {
        let date = usize::try_from(self.selected)
            .ok()
            .and_then(|index| self.sections.get(index))
            .and_then(|section| section.date.as_deref())?;
        format_release_date(date)
    }

    /// Show the version at `index` from the dropdown.
    ///
    /// An index outside the list keeps the current version, so a stale click
    /// never leaves the box empty.
    pub fn select(&self, index: i32) -> Self {
        let in_range = usize::try_from(index)
            .ok()
            .is_some_and(|index| index < self.sections.len());
        Self {
            sections: self.sections.clone(),
            versions: self.versions.clone(),
            selected: if in_range { index } else { self.selected },
        }
    }
}

/// Choose the dropdown entry to show first: the running version when it is in
/// the list, otherwise the newest one. Returns -1 when there are no versions.
fn default_version_index(sections: &[ChangelogSection], running_version: &str) -> i32 {
    if sections.is_empty() {
        return -1;
    }
    sections
        .iter()
        .position(|section| section.version == running_version)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(0)
}

/// Turn a `YYYY-MM-DD` changelog date into `Released 16 Dec 2026`.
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
    Some(format!("Released {day} {month} {year}"))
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
        assert_eq!(sections[0].title(), "1.2.0 — 2026-12-16");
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
    fn the_version_list_is_newest_first_with_dropdown_labels() {
        let view = ChangelogView::from_text(NOTES, "1.2.0");
        let labels = view
            .versions()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();

        assert_eq!(labels, vec!["1.2.0", "1.1.0"]);
    }

    #[test]
    fn release_dates_are_formatted_for_the_about_row() {
        let view = ChangelogView::from_text(NOTES, "1.2.0");
        assert_eq!(
            view.release_date_text().as_deref(),
            Some("Released 16 Dec 2026")
        );

        let older = view.select(1);
        assert_eq!(
            older.release_date_text().as_deref(),
            Some("Released 2 Jan 2026")
        );

        let undated =
            ChangelogView::from_text("## [Unreleased]\n\n### Improved\n\n- Soon.\n", "Unreleased");
        assert_eq!(undated.release_date_text(), None);

        let invalid = ChangelogView::from_text("## [1.0.0] - 2026-13-01\n\n- Note.\n", "1.0.0");
        assert_eq!(invalid.release_date_text(), None);
    }

    #[test]
    fn an_empty_unreleased_section_is_skipped() {
        let view = ChangelogView::from_text(NOTES, "1.2.0");

        assert!(view.versions().iter().all(|label| label != "Unreleased"));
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
        assert_eq!(sections[0].title(), "Unreleased");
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
    fn picking_a_version_shows_only_its_lines() {
        let view = ChangelogView::from_text(NOTES, "1.2.0");

        assert_eq!(view.selected(), 0);
        assert_eq!(
            view.lines().to_vec(),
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

        let older = view.select(1);
        assert_eq!(older.selected(), 1);
        assert_eq!(
            older.lines().to_vec(),
            vec![
                line(ChangelogLineKind::Heading, "Fixed"),
                line(ChangelogLineKind::Bullet, "Older fix."),
                line(ChangelogLineKind::Heading, "Good to know"),
                line(ChangelogLineKind::Bullet, "Older note."),
            ]
        );

        // A click outside the list keeps the current version.
        assert_eq!(older.select(9).selected(), 1);
        assert_eq!(older.select(-1).selected(), 1);
    }

    #[test]
    fn the_download_group_is_left_out() {
        let view = ChangelogView::from_text(NOTES, "1.2.0");

        assert!(view.lines().iter().all(|line| line.text != "Download"
            && !line.text.contains("setup.exe")
            && !line.text.contains("below")));
    }

    #[test]
    fn the_default_selection_follows_the_running_version() {
        let running = ChangelogView::from_text(NOTES, "1.1.0");
        assert_eq!(running.selected(), 1);
        assert_eq!(
            running.lines().to_vec(),
            vec![
                line(ChangelogLineKind::Heading, "Fixed"),
                line(ChangelogLineKind::Bullet, "Older fix."),
                line(ChangelogLineKind::Heading, "Good to know"),
                line(ChangelogLineKind::Bullet, "Older note."),
            ]
        );

        let missing = ChangelogView::from_text(NOTES, "0.9.0");
        assert_eq!(missing.selected(), 0);
        assert!(
            missing
                .lines()
                .iter()
                .any(|line| line.text.starts_with("Feature one:"))
        );

        let empty = ChangelogView::from_text("# What's new\n\n## [Unreleased]\n", "1.0.0");
        assert_eq!(empty.selected(), -1);
        assert!(empty.lines().is_empty());
        assert!(empty.versions().is_empty());
    }

    #[test]
    fn the_embedded_changelog_starts_on_the_running_version() {
        let running = env!("CARGO_PKG_VERSION");
        let view = ChangelogView::new(running);
        let selected = usize::try_from(view.selected()).unwrap_or(usize::MAX);
        let label = view
            .versions()
            .get(selected)
            .map(String::as_str)
            .unwrap_or("");

        assert!(
            label == running,
            "expected the selected version to be {running}, got {label:?}"
        );
        assert!(!view.lines().is_empty());
    }

    #[test]
    fn symbols_the_ui_font_cannot_draw_become_words() {
        let text = "\
## [1.0.0] - 2026-12-16

### Improved

- Open it with the \u{2699} button in the flyout.
";
        let lines = ChangelogView::from_text(text, "1.0.0").lines().to_vec();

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
    }
}
