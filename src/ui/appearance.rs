use std::cell::RefCell;

use gtk::gdk;
use gtk::gio;
use gtk::prelude::*;

pub const ACCENTS: [(&str, adw::AccentColor); 9] = [
    ("blue", adw::AccentColor::Blue),
    ("teal", adw::AccentColor::Teal),
    ("green", adw::AccentColor::Green),
    ("yellow", adw::AccentColor::Yellow),
    ("orange", adw::AccentColor::Orange),
    ("red", adw::AccentColor::Red),
    ("pink", adw::AccentColor::Pink),
    ("purple", adw::AccentColor::Purple),
    ("slate", adw::AccentColor::Slate),
];

thread_local! {
    static PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    /// Kept so its change signal lasts as long as the app.
    static WATCHED: RefCell<Option<gio::Settings>> = const { RefCell::new(None) };
}

fn css(accent: adw::AccentColor, dark: bool) -> String {
    let background = accent.to_rgba();
    let standalone = accent.to_standalone_rgba(dark);
    format!(":root {{ --accent-bg-color: {background}; --accent-color: {standalone}; }}",)
}

/// The style and accent chosen in Preferences, over the system's.
pub fn apply(settings: &gio::Settings) {
    let manager = adw::StyleManager::default();
    manager.set_color_scheme(match settings.string("color-scheme").as_str() {
        "light" => adw::ColorScheme::ForceLight,
        "dark" => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::Default,
    });
    let accent = settings.string("accent");
    let chosen = ACCENTS
        .iter()
        .find(|(name, _)| *name == accent.as_str())
        .map(|(_, color)| *color);
    let Some(display) = gdk::Display::default() else {
        return;
    };
    PROVIDER.with(|cell| {
        if let Some(old) = cell.borrow_mut().take() {
            gtk::style_context_remove_provider_for_display(&display, &old);
        }
        if let Some(accent) = chosen {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&css(accent, manager.is_dark()));
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
            cell.replace(Some(provider));
        }
    });
}

pub fn watch(settings: gio::Settings) {
    apply(&settings);
    settings.connect_changed(None, |settings, key| {
        if key == "color-scheme" || key == "accent" {
            apply(settings);
        }
    });
    let watched = settings.clone();
    adw::StyleManager::default().connect_dark_notify(move |_| apply(&watched));
    WATCHED.with(|cell| cell.replace(Some(settings)));
}
