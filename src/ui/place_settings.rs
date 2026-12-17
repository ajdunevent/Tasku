use std::f64::consts::PI;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use shumate::prelude::*;

use tasku::model::Place;

use super::dialogs::{color_choices, dialog_shell};
use super::symbols;
use super::window::Window;

const EARTH_RADIUS: f64 = 6_371_000.0;
const CIRCLE_POINTS: u32 = 48;

/// Zoom that keeps a circle of `radius` meters in view on a small map.
fn zoom_for(radius: f64, latitude: f64) -> f64 {
    let meters_per_pixel = radius / 60.0;
    let zoom = (156_543.034 * latitude.to_radians().cos() / meters_per_pixel).log2();
    zoom.clamp(3.0, 18.0)
}

fn draw_circle(layer: &shumate::PathLayer, latitude: f64, longitude: f64, radius: f64) {
    layer.remove_all();
    let angular = radius / EARTH_RADIUS;
    let (lat, lon) = (latitude.to_radians(), longitude.to_radians());
    for step in 0..CIRCLE_POINTS {
        let bearing = 2.0 * PI * f64::from(step) / f64::from(CIRCLE_POINTS);
        let point_lat =
            (lat.sin() * angular.cos() + lat.cos() * angular.sin() * bearing.cos()).asin();
        let point_lon = lon
            + (bearing.sin() * angular.sin() * lat.cos())
                .atan2(angular.cos() - lat.sin() * point_lat.sin());
        layer.add_node(&shumate::Coordinate::new_full(
            point_lat.to_degrees(),
            point_lon.to_degrees(),
        ));
    }
}

pub fn present(window: &Rc<Window>, place: Place) {
    let (dialog, done, content) = dialog_shell(&gettext("Place"), 460);

    let registry = shumate::MapSourceRegistry::with_defaults();
    let map = shumate::SimpleMap::builder()
        .height_request(220)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["card"])
        .build();
    if let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) {
        map.set_map_source(Some(&source));
    }
    if let Some(scale) = map.scale() {
        scale.set_visible(false);
    }
    let viewport = map.viewport().expect("a map has a viewport");
    let circle = shumate::PathLayer::new(&viewport);
    circle.set_closed(true);
    circle.set_fill(true);
    let accent = adw::StyleManager::default().accent_color_rgba();
    circle.set_stroke_color(Some(&accent));
    circle.set_fill_color(Some(&gtk::gdk::RGBA::new(
        accent.red(),
        accent.green(),
        accent.blue(),
        0.2,
    )));
    let marker_layer = shumate::MarkerLayer::new(&viewport);
    let marker = shumate::Marker::builder()
        .child(
            &gtk::Image::builder()
                .icon_name("mark-location-symbolic")
                .pixel_size(32)
                .css_classes(["map-pin"])
                .build(),
        )
        .build();
    marker.set_location(place.latitude, place.longitude);
    marker_layer.add_marker(&marker);
    map.add_overlay_layer(&circle);
    map.add_overlay_layer(&marker_layer);
    let radius_m = f64::from(place.radius);
    draw_circle(&circle, place.latitude, place.longitude, radius_m);
    if let Some(inner) = map.map() {
        inner.go_to_full_with_duration(
            place.latitude,
            place.longitude,
            zoom_for(radius_m, place.latitude),
            0,
        );
    }
    content.append(&map);

    let name = adw::EntryRow::builder()
        .title(gettext("Name"))
        .text(place.display_name())
        .build();
    let radius = adw::SpinRow::with_range(25.0, 2000.0, 25.0);
    radius.set_title(&gettext("Reminder Radius"));
    radius.set_subtitle(&gettext("Meters"));
    radius.set_value(radius_m);
    {
        let circle = circle.clone();
        let map = map.clone();
        let (latitude, longitude) = (place.latitude, place.longitude);
        radius.connect_value_notify(move |row| {
            draw_circle(&circle, latitude, longitude, row.value());
            if let Some(inner) = map.map() {
                inner.go_to_full(latitude, longitude, zoom_for(row.value(), latitude));
            }
        });
    }
    let details = adw::PreferencesGroup::new();
    details.add(&name);
    details.add(&radius);
    if !place.address.is_empty() {
        let address = gtk::Label::builder()
            .label(&place.address)
            .xalign(0.0)
            .wrap(true)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["dim-label", "caption"])
            .build();
        content.append(&address);
    }
    content.append(&details);

    let (colors, color) = color_choices(&place.color);
    content.append(&colors);
    let (icon_button, icon) = symbols::chooser(&place.icon);
    content.append(&icon_button);

    let weak = Rc::downgrade(window);
    let dialog_weak = dialog.downgrade();
    done.connect_clicked(move |_| {
        let Some(window) = weak.upgrade() else { return };
        let mut place = place.clone();
        let text = name.text().trim().to_owned();
        if !text.is_empty() {
            place.name = text;
        }
        place.radius = radius.value() as i32;
        place.color = color.borrow().clone();
        place.icon = icon.borrow().clone();
        if let Err(err) = window.store.borrow().save_place(&place) {
            log::warn!("Could not save the place: {err}");
        }
        window.changed();
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(&window.window));
}
