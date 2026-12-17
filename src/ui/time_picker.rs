use chrono::{NaiveTime, Timelike};
use gtk::prelude::*;

use tasku::dates::uses_12h_clock;

#[derive(Clone)]
pub struct TimePicker {
    pub widget: gtk::Box,
    hours: gtk::SpinButton,
    minutes: gtk::SpinButton,
    pm: Option<gtk::ToggleButton>,
}

fn two_digits(spin: &gtk::SpinButton) {
    spin.connect_output(|spin| {
        spin.set_text(&format!("{:02}", spin.value() as i32));
        glib::Propagation::Stop
    });
}

fn spin(lower: f64, upper: f64, step: f64) -> gtk::SpinButton {
    let adjustment = gtk::Adjustment::new(lower, lower, upper, step, step * 5.0, 0.0);
    let spin = gtk::SpinButton::builder()
        .adjustment(&adjustment)
        .orientation(gtk::Orientation::Vertical)
        .numeric(true)
        .wrap(true)
        .width_chars(2)
        .css_classes(["time-spin"])
        .build();
    two_digits(&spin);
    spin
}

impl TimePicker {
    pub fn new(initial: NaiveTime) -> Self {
        let twelve = uses_12h_clock();
        let hours = if twelve {
            spin(1.0, 12.0, 1.0)
        } else {
            spin(0.0, 23.0, 1.0)
        };
        let minutes = spin(0.0, 59.0, 1.0);
        let widget = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::Center)
            .build();
        widget.append(&hours);
        widget.append(
            &gtk::Label::builder()
                .label(":")
                .css_classes(["time-spin"])
                .build(),
        );
        widget.append(&minutes);
        let pm = twelve.then(|| {
            let button = gtk::ToggleButton::builder()
                .valign(gtk::Align::Center)
                .margin_start(6)
                .build();
            let update = |button: &gtk::ToggleButton| {
                button.set_label(if button.is_active() { "PM" } else { "AM" });
            };
            update(&button);
            button.connect_toggled(update);
            widget.append(&button);
            button
        });
        let picker = Self {
            widget,
            hours,
            minutes,
            pm,
        };
        picker.set_time(initial);
        picker
    }

    pub fn set_time(&self, time: NaiveTime) {
        match &self.pm {
            Some(pm) => {
                let hour = match time.hour() % 12 {
                    0 => 12,
                    hour => hour,
                };
                self.hours.set_value(f64::from(hour));
                pm.set_active(time.hour() >= 12);
            }
            None => self.hours.set_value(f64::from(time.hour())),
        }
        self.minutes.set_value(f64::from(time.minute()));
    }

    pub fn time(&self) -> NaiveTime {
        let mut hour = self.hours.value() as u32;
        if let Some(pm) = &self.pm {
            hour %= 12;
            if pm.is_active() {
                hour += 12;
            }
        }
        NaiveTime::from_hms_opt(hour.min(23), (self.minutes.value() as u32).min(59), 0)
            .unwrap_or(NaiveTime::MIN)
    }
}
