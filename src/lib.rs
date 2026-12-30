pub mod actions;
pub mod background;
pub mod caldav;
#[rustfmt::skip]
#[allow(dead_code)]
pub mod config;
pub mod dates;
pub mod eds;
pub mod feedback;
pub mod files;
pub mod geocode;
pub mod goa;
pub mod ical;
pub mod location;
pub mod lockscreen;
pub mod markdown;
pub mod model;
pub mod notify;
pub mod query;
pub mod recurrence;
pub mod reminders;
pub mod secrets;
pub mod service;
pub mod settings;
pub mod snooze;
pub mod store;
pub mod sync;
pub mod sync_times;
pub mod tls;
pub mod version;
pub mod vtodo;
pub mod wake_timer;
pub mod waked;

use gettextrs::LocaleCategory;

use self::config::{GETTEXT_PACKAGE, LOCALEDIR};

pub fn init_gettext() {
    gettextrs::setlocale(LocaleCategory::LcAll, "");
    gettextrs::bindtextdomain(GETTEXT_PACKAGE, LOCALEDIR).expect("Unable to bind the text domain");
    gettextrs::bind_textdomain_codeset(GETTEXT_PACKAGE, "UTF-8")
        .expect("Unable to set the text domain encoding");
    gettextrs::textdomain(GETTEXT_PACKAGE).expect("Unable to switch to the text domain");
}

pub fn init_logging() {
    struct GlibLogger(log::LevelFilter);

    impl log::Log for GlibLogger {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= self.0
        }

        fn log(&self, record: &log::Record) {
            if !self.enabled(record.metadata()) {
                return;
            }
            let level = match record.level() {
                log::Level::Error => glib::LogLevel::Critical,
                log::Level::Warn => glib::LogLevel::Warning,
                log::Level::Info => glib::LogLevel::Info,
                log::Level::Debug | log::Level::Trace => glib::LogLevel::Debug,
            };
            glib::g_log!("tasku", level, "{}", record.args());
        }

        fn flush(&self) {}
    }

    let filter = if config::PROFILE == "Devel" {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    };

    if log::set_boxed_logger(Box::new(GlibLogger(filter))).is_ok() {
        log::set_max_level(filter);
    }
}
