pub mod accounts;
pub mod appearance;
pub mod application;
pub mod dialogs;
pub mod editor_layout;
pub mod filter_dialog;
pub mod markdown_view;
pub mod move_buttons;
pub mod place_picker;
pub mod place_settings;
pub mod preferences;
pub mod reminder_card;
pub mod reminder_popup;
pub mod reminders_page;
pub mod service_link;
pub mod sidebar_order;
pub mod symbols;
pub mod task_extras;
pub mod task_page;
pub mod task_row;
pub mod time_picker;
pub mod window;

use gtk::prelude::*;

pub fn object<T: IsA<glib::Object>>(builder: &gtk::Builder, id: &str) -> T {
    builder
        .object(id)
        .unwrap_or_else(|| panic!("The UI file has no object {id:?}"))
}

pub fn priority_class(priority: tasku::model::Priority) -> &'static str {
    use tasku::model::Priority;
    match priority {
        Priority::High => "priority-high",
        Priority::Medium => "priority-medium",
        Priority::Low => "priority-low",
        Priority::None => "priority-none",
    }
}

pub fn priority_name(priority: tasku::model::Priority) -> String {
    use gettextrs::gettext;
    use tasku::model::Priority;
    match priority {
        Priority::High => gettext("High"),
        Priority::Medium => gettext("Medium"),
        Priority::Low => gettext("Low"),
        Priority::None => gettext("None"),
    }
}

pub fn color_dot(color: &str) -> gtk::Widget {
    let dot = gtk::DrawingArea::builder()
        .content_width(12)
        .content_height(12)
        .valign(gtk::Align::Center)
        .build();
    let rgba = gtk::gdk::RGBA::parse(color).ok();
    dot.set_draw_func(move |area, cr, width, height| {
        let radius = f64::from(width.min(height)) / 2.0;
        cr.arc(
            f64::from(width) / 2.0,
            f64::from(height) / 2.0,
            radius,
            0.0,
            std::f64::consts::TAU,
        );
        match rgba {
            Some(rgba) => cr.set_source_rgba(
                f64::from(rgba.red()),
                f64::from(rgba.green()),
                f64::from(rgba.blue()),
                1.0,
            ),
            None => {
                let fg = area.color();
                cr.set_source_rgba(
                    f64::from(fg.red()),
                    f64::from(fg.green()),
                    f64::from(fg.blue()),
                    0.35,
                );
            }
        }
        let _ = cr.fill();
    });
    dot.upcast()
}
