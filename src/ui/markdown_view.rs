use gtk::prelude::*;
use gtk::{gdk, pango};
use tasku::markdown::{self, Style};

const HEADING_SCALES: [f64; 6] = [1.6, 1.4, 1.2, 1.1, 1.0, 1.0];

fn tag_name(style: Style) -> String {
    match style {
        Style::Strong => "md-strong".into(),
        Style::Emphasis => "md-emphasis".into(),
        Style::Strikethrough => "md-strike".into(),
        Style::Code => "md-code".into(),
        Style::Heading(level) => format!("md-h{}", level.clamp(1, 6)),
        Style::Link => "md-link".into(),
        Style::Quote => "md-quote".into(),
        Style::CodeBlock => "md-code-block".into(),
        Style::Mark => "md-mark".into(),
    }
}

fn create_tags(buffer: &gtk::TextBuffer) {
    let table = buffer.tag_table();
    let add = |tag: gtk::TextTag| {
        table.add(&tag);
    };
    add(gtk::TextTag::builder()
        .name("md-strong")
        .weight(700)
        .build());
    add(gtk::TextTag::builder()
        .name("md-emphasis")
        .style(pango::Style::Italic)
        .build());
    add(gtk::TextTag::builder()
        .name("md-strike")
        .strikethrough(true)
        .build());
    add(gtk::TextTag::builder()
        .name("md-code")
        .family("monospace")
        .build());
    add(gtk::TextTag::builder()
        .name("md-code-block")
        .family("monospace")
        .build());
    add(gtk::TextTag::builder()
        .name("md-link")
        .underline(pango::Underline::Single)
        .build());
    add(gtk::TextTag::builder()
        .name("md-quote")
        .style(pango::Style::Italic)
        .left_margin(12)
        .build());
    for (index, scale) in HEADING_SCALES.iter().enumerate() {
        add(gtk::TextTag::builder()
            .name(format!("md-h{}", index + 1))
            .weight(700)
            .scale(*scale)
            .build());
    }
    add(gtk::TextTag::builder()
        .name("md-url")
        .underline(pango::Underline::Single)
        .build());
    // Created last, so it takes priority over the styles it sits in.
    add(gtk::TextTag::builder()
        .name("md-mark")
        .underline(pango::Underline::None)
        .strikethrough(false)
        .build());
}

thread_local! {
    static LINKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn set_links(enabled: bool) {
    LINKS.set(enabled);
}

/// Styles the notes as they are typed, keeping the syntax visible but dimmed.
pub fn attach(view: &gtk::TextView) {
    let buffer = view.buffer();
    create_tags(&buffer);
    let weak = view.downgrade();
    buffer.connect_changed(move |_| {
        if let Some(view) = weak.upgrade() {
            restyle(&view);
        }
    });
    let click = gtk::GestureClick::builder()
        .button(gtk::gdk::BUTTON_PRIMARY)
        .build();
    click.connect_released(|gesture, _, x, y| {
        let Some(view) = gesture.widget().and_downcast::<gtk::TextView>() else {
            return;
        };
        if let Some(target) = link_at(&view, x, y) {
            gtk::UriLauncher::new(&target).launch(
                view.root().and_downcast_ref::<gtk::Window>(),
                gtk::gio::Cancellable::NONE,
                |result| {
                    if let Err(err) = result {
                        log::warn!("Could not open the link: {err}");
                    }
                },
            );
        }
    });
    view.add_controller(click);
}

fn link_at(view: &gtk::TextView, x: f64, y: f64) -> Option<String> {
    let buffer = view.buffer();
    if !LINKS.get() || buffer.has_selection() {
        return None;
    }
    let tag = buffer.tag_table().lookup("md-url")?;
    let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
    let iter = view.iter_at_location(bx, by)?;
    if !iter.has_tag(&tag) {
        return None;
    }
    let mut start = iter;
    if !start.starts_tag(Some(&tag)) {
        start.backward_to_tag_toggle(Some(&tag));
    }
    let mut end = iter;
    end.forward_to_tag_toggle(Some(&tag));
    let text = buffer.text(&start, &end, false);
    markdown::web_links(&text)
        .into_iter()
        .next()
        .map(|(_, target)| target)
}

pub fn restyle(view: &gtk::TextView) {
    let buffer = view.buffer();
    let (start, end) = buffer.bounds();
    let table = buffer.tag_table();
    table.foreach(|tag| {
        if tag.name().is_some_and(|name| name.starts_with("md-")) {
            buffer.remove_tag(tag, &start, &end);
        }
    });
    let text = buffer.text(&start, &end, false);
    let offsets = char_offsets(&text);
    if LINKS.get() {
        if let Some(url) = table.lookup("md-url") {
            url.set_foreground_rgba(Some(&adw::StyleManager::default().accent_color_rgba()));
        }
        for (range, _) in markdown::web_links(&text) {
            let from = buffer.iter_at_offset(offsets[range.start]);
            let to = buffer.iter_at_offset(offsets[range.end]);
            buffer.apply_tag_by_name("md-url", &from, &to);
        }
    }
    if !markdown::enabled() {
        return;
    }
    if let Some(mark) = table.lookup("md-mark") {
        let color = view.color();
        mark.set_foreground_rgba(Some(&gdk::RGBA::new(
            color.red(),
            color.green(),
            color.blue(),
            color.alpha() * 0.45,
        )));
    }
    for span in markdown::spans(&text) {
        let from = buffer.iter_at_offset(offsets[span.range.start]);
        let to = buffer.iter_at_offset(offsets[span.range.end]);
        buffer.apply_tag_by_name(&tag_name(span.style), &from, &to);
    }
}

/// The character offset of every byte offset, end included.
fn char_offsets(text: &str) -> Vec<i32> {
    let mut offsets = vec![0; text.len() + 1];
    let mut count = 0;
    for (index, ch) in text.char_indices() {
        for slot in &mut offsets[index..index + ch.len_utf8()] {
            *slot = count;
        }
        count += 1;
    }
    offsets[text.len()] = count;
    offsets
}
