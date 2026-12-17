//! Markdown in titles and notes. The stored text is never changed.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

static ENABLED: AtomicBool = AtomicBool::new(false);
static LINKS: AtomicBool = AtomicBool::new(false);

pub fn set_links(enabled: bool) {
    LINKS.store(enabled, Ordering::Relaxed);
}

fn links() -> bool {
    LINKS.load(Ordering::Relaxed)
}

fn link_target(word: &str) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(word.to_owned())
    } else if lower.starts_with("www.") && word.len() > 4 {
        Some(format!("https://{word}"))
    } else {
        None
    }
}

/// Byte ranges of the web addresses in `text`, with where each leads.
pub fn web_links(text: &str) -> Vec<(Range<usize>, String)> {
    let mut found = Vec::new();
    let mut offset = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let bare = word.trim_end();
        let trimmed =
            bare.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'', ']', '>']);
        let lead = trimmed.len() - trimmed.trim_start_matches(['(', '<', '[', '"', '\'']).len();
        let trimmed = &trimmed[lead..];
        if let Some(target) = link_target(trimmed) {
            let start = offset + lead;
            found.push((start..start + trimmed.len(), target));
        }
        offset += word.len();
    }
    found
}

/// Pango markup for plain text, with web addresses made into links.
pub fn linkify(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, target) in web_links(text) {
        out.push_str(&glib::markup_escape_text(&text[at..range.start]));
        out.push_str(&format!(
            "<a href=\"{}\">{}</a>",
            glib::markup_escape_text(&target),
            glib::markup_escape_text(&text[range.clone()])
        ));
        at = range.end;
    }
    out.push_str(&glib::markup_escape_text(&text[at..]));
    out
}

/// Markup for plain text, linked when links are on.
pub fn text_markup(text: &str) -> String {
    if links() {
        linkify(text)
    } else {
        glib::markup_escape_text(text).to_string()
    }
}

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Pango markup for a title, formatted when Markdown is on.
pub fn display_markup(title: &str) -> String {
    if enabled() {
        title_markup(title)
    } else {
        text_markup(title)
    }
}

/// Plain text for a title where markup cannot go, such as a notification.
pub fn display_plain(title: &str) -> String {
    if enabled() {
        plain_title(title)
    } else {
        title.to_owned()
    }
}

/// The first line of notes with text.
pub fn first_line(notes: &str) -> Option<String> {
    let text = if enabled() {
        plain(notes)
    } else {
        notes.to_owned()
    };
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Strong,
    Emphasis,
    Strikethrough,
    Code,
    Heading(u8),
    Link,
    Quote,
    CodeBlock,
    /// Syntax such as `**` or `# `.
    Mark,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// Byte offsets into the text.
    pub range: Range<usize>,
    pub style: Style,
}

fn options() -> Options {
    Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

fn style_of(tag: &Tag) -> Option<Style> {
    Some(match tag {
        Tag::Strong => Style::Strong,
        Tag::Emphasis => Style::Emphasis,
        Tag::Strikethrough => Style::Strikethrough,
        Tag::Heading { level, .. } => Style::Heading(*level as u8),
        Tag::Link { .. } => Style::Link,
        Tag::BlockQuote(_) => Style::Quote,
        Tag::CodeBlock(_) => Style::CodeBlock,
        _ => return None,
    })
}

fn has_marks(tag: &Tag) -> bool {
    style_of(tag).is_some() || matches!(tag, Tag::Item)
}

/// Sorted, merged ranges.
fn union(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| range.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for range in ranges.into_iter().filter(|range| !range.is_empty()) {
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => out.push(range),
        }
    }
    out
}

fn subtract(ranges: &[Range<usize>], holes: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for range in ranges {
        let mut start = range.start;
        for hole in holes {
            if hole.end <= start || hole.start >= range.end {
                continue;
            }
            if hole.start > start {
                out.push(start..hole.start);
            }
            start = start.max(hole.end);
        }
        if start < range.end {
            out.push(start..range.end);
        }
    }
    out
}

pub fn spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut marked = Vec::new();
    let mut content = Vec::new();
    for (event, range) in Parser::new_ext(text, options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if let Some(style) = style_of(&tag) {
                    spans.push(Span {
                        range: range.clone(),
                        style,
                    });
                }
                if has_marks(&tag) {
                    marked.push(range);
                }
            }
            Event::Code(code) => {
                spans.push(Span {
                    range: range.clone(),
                    style: Style::Code,
                });
                if let Some(at) = text[range.clone()].find(code.as_ref()) {
                    let start = range.start + at;
                    content.push(start..start + code.len());
                }
                marked.push(range);
            }
            Event::TaskListMarker(_) => marked.push(range),
            Event::Text(_) | Event::SoftBreak | Event::HardBreak => content.push(range),
            _ => {}
        }
    }
    let marks = subtract(&union(marked), &union(content));
    spans.extend(marks.into_iter().map(|range| Span {
        range,
        style: Style::Mark,
    }));
    spans
}

/// Titles that are anything but one paragraph, such as `1. Milk`, stay as typed.
fn single_paragraph(text: &str) -> bool {
    let mut events = Parser::new_ext(text, options());
    matches!(events.next(), Some(Event::Start(Tag::Paragraph)))
        && events.all(|event| !matches!(event, Event::Start(Tag::Paragraph)))
}

/// Pango markup for one line, such as a task title.
pub fn title_markup(text: &str) -> String {
    if !single_paragraph(text) {
        return text_markup(text);
    }
    let mut out = String::new();
    let mut in_link = false;
    for event in Parser::new_ext(text, options()) {
        match event {
            Event::Text(text) if !in_link => out.push_str(&text_markup(&text)),
            Event::Text(text) => out.push_str(&glib::markup_escape_text(&text)),
            Event::Code(code) => {
                out.push_str("<tt>");
                out.push_str(&glib::markup_escape_text(&code));
                out.push_str("</tt>");
            }
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            Event::Start(Tag::Strong) => out.push_str("<b>"),
            Event::End(TagEnd::Strong) => out.push_str("</b>"),
            Event::Start(Tag::Emphasis) => out.push_str("<i>"),
            Event::End(TagEnd::Emphasis) => out.push_str("</i>"),
            Event::Start(Tag::Strikethrough) => out.push_str("<s>"),
            Event::End(TagEnd::Strikethrough) => out.push_str("</s>"),
            Event::Start(Tag::Link { dest_url, .. }) if links() => {
                in_link = true;
                out.push_str(&format!(
                    "<a href=\"{}\">",
                    glib::markup_escape_text(&dest_url)
                ));
            }
            Event::End(TagEnd::Link) if in_link => {
                in_link = false;
                out.push_str("</a>");
            }
            Event::Start(Tag::Link { .. }) => out.push_str("<u>"),
            Event::End(TagEnd::Link) => out.push_str("</u>"),
            _ => {}
        }
    }
    out
}

pub fn plain_title(text: &str) -> String {
    if !single_paragraph(text) {
        return text.to_owned();
    }
    plain(text).trim().to_owned()
}

/// The text without its syntax, one line per block.
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    for event in Parser::new_ext(text, options()) {
        match event {
            Event::Text(text) | Event::Code(text) => out.push_str(&text),
            Event::SoftBreak => out.push(' '),
            Event::HardBreak
            | Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item)
                if !out.ends_with('\n') =>
            {
                out.push('\n');
            }
            _ => {}
        }
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(text: &str) -> Vec<&str> {
        let mut found: Vec<_> = spans(text)
            .into_iter()
            .filter(|span| span.style == Style::Mark)
            .map(|span| span.range)
            .collect();
        found.sort_by_key(|range| range.start);
        found.into_iter().map(|range| &text[range]).collect()
    }

    #[test]
    fn marks_are_the_syntax() {
        assert_eq!(marks("a **bold** b"), ["**", "**"]);
        assert_eq!(marks("# Title"), ["# "]);
        assert_eq!(marks("use `cargo` here"), ["`", "`"]);
        assert_eq!(marks("[site](https://x.org)"), ["[", "](https://x.org)"]);
        assert_eq!(marks("- one\n- two"), ["- ", "\n- "]);
        assert_eq!(marks("- [x] done"), ["- [x] "]);
        assert_eq!(marks("plain"), Vec::<&str>::new());
    }

    #[test]
    fn styles_cover_the_element() {
        let found = spans("x *em* y");
        assert!(found.contains(&Span {
            range: 2..6,
            style: Style::Emphasis
        }));
        assert!(
            spans("## H")
                .iter()
                .any(|span| span.style == Style::Heading(2))
        );
    }

    #[test]
    fn titles() {
        assert_eq!(
            title_markup("Buy **milk** & eggs"),
            "Buy <b>milk</b> &amp; eggs"
        );
        assert_eq!(title_markup("1. Milk"), "1. Milk");
        assert_eq!(title_markup("# Not a heading"), "# Not a heading");
        assert_eq!(plain_title("Call ~~Bob~~ `Al`"), "Call Bob Al");
        assert_eq!(plain_title("- milk"), "- milk");
    }

    #[test]
    fn links() {
        assert_eq!(
            linkify("see https://x.org/a?b=1&c=2, or www.y.com."),
            "see <a href=\"https://x.org/a?b=1&amp;c=2\">https://x.org/a?b=1&amp;c=2</a>, \
             or <a href=\"https://www.y.com\">www.y.com</a>."
        );
        assert_eq!(linkify("no <links> here"), "no &lt;links&gt; here");
        assert_eq!(
            linkify("(see https://a.b)"),
            "(see <a href=\"https://a.b\">https://a.b</a>)"
        );
    }

    #[test]
    fn plain_text() {
        assert_eq!(plain("# Plan\n\n- **one**\n- two"), "Plan\none\ntwo");
    }
}
