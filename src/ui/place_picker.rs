use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use shumate::prelude::*;

use tasku::geocode::{self, Found};
use tasku::location;
use tasku::model::{Geofence, Place};

use super::dialogs::dialog_shell;
use super::window::Window;

const STREET_ZOOM: f64 = 16.0;

struct Picker {
    map: shumate::SimpleMap,
    viewport: shumate::Viewport,
    name: adw::EntryRow,
    address: gtk::Label,
    results: gtk::ListBox,
    recents: adw::PreferencesGroup,
    /// Set while the map moves for a reason other than the person panning it.
    moving_by_code: Cell<bool>,
    name_edited: Cell<bool>,
    lookup: RefCell<Option<glib::SourceId>>,
    search_generation: Cell<u32>,
}

impl Picker {
    fn center(&self) -> (f64, f64) {
        (self.viewport.latitude(), self.viewport.longitude())
    }

    fn go_to(self: &Rc<Self>, latitude: f64, longitude: f64) {
        self.moving_by_code.set(true);
        if let Some(map) = self.map.map() {
            map.go_to_full(
                latitude,
                longitude,
                self.viewport.zoom_level().max(STREET_ZOOM),
            );
            let weak = Rc::downgrade(self);
            let duration = u64::from(map.go_to_duration()).max(500) + 300;
            glib::timeout_add_local_once(std::time::Duration::from_millis(duration), move || {
                if let Some(this) = weak.upgrade() {
                    this.moving_by_code.set(false);
                }
            });
        }
    }

    fn show(&self, name: &str, address: &str) {
        self.name.set_text(name);
        self.name_edited.set(false);
        self.address.set_label(address);
        self.address.set_visible(!address.is_empty());
    }

    fn look_up_later(self: &Rc<Self>) {
        if let Some(source) = self.lookup.take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source =
            glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
                let Some(this) = weak.upgrade() else { return };
                this.lookup.replace(None);
                if this.name_edited.get() {
                    return;
                }
                let (latitude, longitude) = this.center();
                let weak = Rc::downgrade(&this);
                glib::spawn_future_local(async move {
                    let found =
                        gio::spawn_blocking(move || geocode::reverse(latitude, longitude)).await;
                    let Some(this) = weak.upgrade() else { return };
                    match found {
                        Ok(Ok(Some(found))) if !this.name_edited.get() => {
                            this.show(&found.name, &found.address);
                        }
                        Ok(Err(err)) => log::info!("Address lookup failed: {err}"),
                        _ => {}
                    }
                });
            });
        self.lookup.replace(Some(source));
    }

    fn search(self: &Rc<Self>, query: String) {
        let generation = self.search_generation.get() + 1;
        self.search_generation.set(generation);
        while let Some(child) = self.results.first_child() {
            self.results.remove(&child);
        }
        let searching = !query.trim().is_empty();
        self.results.set_visible(searching);
        self.recents
            .set_visible(!searching && self.recents.first_child().is_some());
        if !searching {
            return;
        }
        let near = Some(self.center());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || geocode::search(&query, near)).await;
            let Some(this) = weak.upgrade() else { return };
            if this.search_generation.get() != generation {
                return;
            }
            let results = match found {
                Ok(Ok(results)) => results,
                Ok(Err(err)) => {
                    log::info!("Place search failed: {err}");
                    Vec::new()
                }
                Err(_) => Vec::new(),
            };
            if results.is_empty() {
                this.results.append(
                    &adw::ActionRow::builder()
                        .title(gettext("No places found"))
                        .css_classes(["dim-label"])
                        .build(),
                );
            }
            for result in results {
                this.results.append(&this.result_row(result));
            }
        });
    }

    fn result_row(self: &Rc<Self>, found: Found) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&found.name))
            .subtitle(glib::markup_escape_text(&found.address))
            .subtitle_lines(1)
            .activatable(true)
            .build();
        let weak = Rc::downgrade(self);
        row.connect_activated(move |_| {
            let Some(this) = weak.upgrade() else { return };
            this.go_to(found.latitude, found.longitude);
            this.show(&found.name, &found.address);
            this.results.set_visible(false);
        });
        row
    }
}

pub fn pick(window: &Rc<Window>, task: i64) {
    shumate::functions::set_user_agent(Some(&format!(
        "Tasku/{} (https://dev.dunevent.net/aj/Tasku)",
        tasku::config::VERSION
    )));
    let (existing, places) = {
        let store = window.store.borrow();
        let geofence = store.geofence(task).ok().flatten();
        let places = store.places().unwrap_or_default();
        let place = geofence.and_then(|g| places.iter().find(|p| p.id == g.place_id).cloned());
        (geofence.zip(place), places)
    };

    let (dialog, done_button, content) = dialog_shell(&gettext("Location"), 460);

    let search = gtk::SearchEntry::builder()
        .placeholder_text(gettext("Search for a place"))
        .search_delay(800)
        .build();
    content.append(&search);
    let results = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .visible(false)
        .build();
    content.append(&results);

    let registry = shumate::MapSourceRegistry::with_defaults();
    let map = shumate::SimpleMap::builder()
        .height_request(240)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["card"])
        .build();
    if let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) {
        map.set_map_source(Some(&source));
    }
    if let Some(scale) = map.scale() {
        scale.set_visible(false);
    }
    let pin = gtk::Image::builder()
        .icon_name("mark-location-symbolic")
        .pixel_size(32)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .margin_bottom(32)
        .can_target(false)
        .css_classes(["map-pin"])
        .build();
    let here = gtk::Button::builder()
        .icon_name("find-location-symbolic")
        .tooltip_text(gettext("Use My Location"))
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .margin_top(6)
        .margin_start(6)
        .css_classes(["osd", "circular"])
        .build();
    let overlay = gtk::Overlay::builder().child(&map).build();
    overlay.add_overlay(&pin);
    overlay.add_overlay(&here);
    content.append(&overlay);

    let name = adw::EntryRow::builder().title(gettext("Name")).build();
    let address = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .margin_start(12)
        .margin_end(12)
        .css_classes(["dim-label", "caption"])
        .visible(false)
        .build();
    let radius = adw::SpinRow::with_range(25.0, 2000.0, 25.0);
    radius.set_title(&gettext("Radius"));
    radius.set_subtitle(&gettext("Meters"));
    let (arrive, leave) = match &existing {
        Some((geofence, _)) => (geofence.arrival, geofence.departure),
        None => tasku::settings::default_location_reminder(&window.settings),
    };
    let arriving = adw::SwitchRow::builder()
        .title(gettext("Remind When Arriving"))
        .active(arrive)
        .build();
    let leaving = adw::SwitchRow::builder()
        .title(gettext("Remind When Leaving"))
        .active(leave)
        .build();
    let details = adw::PreferencesGroup::new();
    details.add(&name);
    details.add(&radius);
    details.add(&arriving);
    details.add(&leaving);
    content.append(&address);
    content.append(&details);

    let recents = adw::PreferencesGroup::builder()
        .title(gettext("Places"))
        .visible(!places.is_empty())
        .build();
    content.append(&recents);

    let viewport = map.viewport().expect("a map has a viewport");
    let picker = Rc::new(Picker {
        map: map.clone(),
        viewport: viewport.clone(),
        name: name.clone(),
        address,
        results,
        recents: recents.clone(),
        moving_by_code: Cell::new(false),
        name_edited: Cell::new(false),
        lookup: RefCell::default(),
        search_generation: Cell::new(0),
    });

    for place in &places {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&place.display_name()))
            .subtitle(glib::markup_escape_text(&place.address))
            .subtitle_lines(1)
            .activatable(true)
            .build();
        let weak = Rc::downgrade(&picker);
        let place = place.clone();
        let radius = radius.clone();
        row.connect_activated(move |_| {
            let Some(picker) = weak.upgrade() else { return };
            picker.go_to(place.latitude, place.longitude);
            picker.show(&place.name, &place.address);
            radius.set_value(f64::from(place.radius));
        });
        recents.add(&row);
    }

    match &existing {
        Some((_, place)) => {
            viewport.set_zoom_level(STREET_ZOOM);
            if let Some(map) = map.map() {
                map.center_on(place.latitude, place.longitude);
            }
            picker.show(&place.name, &place.address);
            radius.set_value(f64::from(place.radius));
        }
        None => {
            viewport.set_zoom_level(3.0);
            radius.set_value(f64::from(tasku::model::DEFAULT_RADIUS));
        }
    }

    {
        let weak = Rc::downgrade(&picker);
        name.connect_changed(move |_| {
            if let Some(picker) = weak.upgrade() {
                picker.name_edited.set(true);
            }
        });
    }
    {
        let weak = Rc::downgrade(&picker);
        let moved = move || {
            let Some(picker) = weak.upgrade() else { return };
            if picker.moving_by_code.get() {
                return;
            }
            picker.name_edited.set(false);
            picker.look_up_later();
        };
        let moved = Rc::new(moved);
        let again = moved.clone();
        viewport.connect_latitude_notify(move |_| moved());
        viewport.connect_longitude_notify(move |_| again());
    }

    {
        let weak = Rc::downgrade(&picker);
        search.connect_search_changed(move |entry| {
            if let Some(picker) = weak.upgrade() {
                picker.search(entry.text().to_string());
            }
        });
    }
    let locate = {
        let weak = Rc::downgrade(&picker);
        move |button: Option<gtk::Button>| {
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                if let Some(button) = &button {
                    button.set_sensitive(false);
                }
                let fix = location::current(20).await;
                if let Some(button) = &button {
                    button.set_sensitive(true);
                }
                let (Some(picker), Some(fix)) = (weak.upgrade(), fix) else {
                    return;
                };
                picker.go_to(fix.latitude, fix.longitude);
                picker.name_edited.set(false);
                picker.look_up_later();
            });
        }
    };
    {
        let locate = locate.clone();
        here.connect_clicked(move |button| locate(Some(button.clone())));
    }
    if existing.is_none() {
        locate(None);
    }

    if existing.is_some() {
        let remove = gtk::Button::builder()
            .label(gettext("_Remove Location"))
            .use_underline(true)
            .halign(gtk::Align::Center)
            .css_classes(["pill", "destructive-action"])
            .build();
        let window = window.clone();
        let weak = dialog.downgrade();
        remove.connect_clicked(move |_| {
            if let Err(err) = window.store.borrow().set_geofence(task, None) {
                log::warn!("Could not remove the location: {err}");
            }
            window.location_changed();
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        });
        content.append(&remove);
    }

    let parent = window.window.clone();
    let window = window.clone();
    let weak = dialog.downgrade();
    done_button.connect_clicked(move |_| {
        let (latitude, longitude) = picker.center();
        let mut place = match &existing {
            Some((_, place)) if place.is_at(latitude, longitude) => place.clone(),
            _ => Place::new("", latitude, longitude),
        };
        place.name = picker.name.text().trim().to_owned();
        place.address = picker.address.label().to_string();
        place.radius = radius.value() as i32;
        let result = {
            let store = window.store.borrow();
            store.save_place(&place).and_then(|place_id| {
                let geofence = Geofence {
                    task_id: task,
                    place_id,
                    arrival: arriving.is_active(),
                    departure: leaving.is_active(),
                };
                if place.id == 0 {
                    let mut saved = place.clone();
                    saved.id = place_id;
                    store.save_place(&saved)?;
                }
                store.set_geofence(task, Some(&geofence))
            })
        };
        if let Err(err) = result {
            log::warn!("Could not save the location: {err}");
        }
        window.location_changed();
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(&parent));
}
