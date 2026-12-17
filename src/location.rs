use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use futures_util::StreamExt;
use gio::prelude::*;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const LOCATION: &str = "org.freedesktop.portal.Location";

/// The portal's street level, which GeoClue serves from Wi-Fi and cell data
/// without holding GPS on.
const STREET: u32 = 4;
const EXACT: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fix {
    pub latitude: f64,
    pub longitude: f64,
    /// Meters.
    pub accuracy: f64,
}

impl Fix {
    fn from_portal(location: &HashMap<String, glib::Variant>) -> Option<Self> {
        let value = |key: &str| location.get(key).and_then(glib::Variant::get::<f64>);
        Some(Self {
            latitude: value("Latitude")?,
            longitude: value("Longitude")?,
            accuracy: value("Accuracy").unwrap_or(0.0).max(0.0),
        })
    }
}

type FixHandler = Rc<dyn Fn(Fix)>;

pub struct Tracker {
    session: RefCell<Option<String>>,
    subscription: RefCell<Option<gio::SignalSubscription>>,
    generation: Cell<u64>,
    running: Cell<bool>,
    on_fix: FixHandler,
}

impl Tracker {
    pub fn new(on_fix: impl Fn(Fix) + 'static) -> Rc<Self> {
        Rc::new(Self {
            session: RefCell::default(),
            subscription: RefCell::default(),
            generation: Cell::new(0),
            running: Cell::new(false),
            on_fix: Rc::new(on_fix),
        })
    }

    pub fn is_running(&self) -> bool {
        self.running.get()
    }

    pub fn stop(&self) {
        self.generation.set(self.generation.get() + 1);
        self.running.set(false);
        self.subscription.replace(None);
        if let Some(session) = self.session.take() {
            glib::spawn_future_local(async move {
                if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
                    let _ = bus
                        .call_future(
                            Some(PORTAL),
                            &session,
                            "org.freedesktop.portal.Session",
                            "Close",
                            None,
                            None,
                            gio::DBusCallFlags::NONE,
                            -1,
                        )
                        .await;
                }
            });
        }
    }

    pub fn start(self: &Rc<Self>, exact: bool, interval_seconds: u32, distance_meters: u32) {
        self.stop();
        self.running.set(true);
        let generation = self.generation.get();
        let tracker = Rc::downgrade(self);
        let accuracy = if exact { EXACT } else { STREET };
        glib::spawn_future_local(async move {
            let result = start_session(
                &tracker,
                generation,
                accuracy,
                interval_seconds,
                distance_meters,
            )
            .await;
            if let Err(message) = result {
                log::info!("Location unavailable: {message}");
                if let Some(tracker) = tracker.upgrade()
                    && tracker.generation.get() == generation
                {
                    tracker.subscription.replace(None);
                    tracker.running.set(false);
                }
            }
        });
    }
}

fn token() -> String {
    format!("tasku{}", glib::random_int())
}

async fn start_session(
    tracker: &Weak<Tracker>,
    generation: u64,
    accuracy: u32,
    interval_seconds: u32,
    distance_meters: u32,
) -> Result<(), String> {
    let bus = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|err| err.to_string())?;
    let options = glib::VariantDict::new(None);
    options.insert("session_handle_token", token());
    options.insert("distance-threshold", distance_meters);
    options.insert("time-threshold", interval_seconds);
    options.insert("accuracy", accuracy);
    let reply = bus
        .call_future(
            Some(PORTAL),
            PORTAL_PATH,
            LOCATION,
            "CreateSession",
            Some(&glib::Variant::tuple_from_iter([options.end()])),
            None,
            gio::DBusCallFlags::NONE,
            -1,
        )
        .await
        .map_err(|err| err.to_string())?;
    let session = reply
        .child_value(0)
        .str()
        .ok_or_else(|| "unexpected portal reply".to_owned())?
        .to_owned();

    let Some(owner) = tracker.upgrade() else {
        return Ok(());
    };
    if owner.generation.get() != generation {
        return Ok(());
    }
    owner.session.replace(Some(session.clone()));
    let on_fix = owner.on_fix.clone();
    let session_path = session.clone();
    let subscription = bus.subscribe_to_signal(
        Some(PORTAL),
        Some(LOCATION),
        Some("LocationUpdated"),
        Some(PORTAL_PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let parameters = signal.parameters;
            if parameters.child_value(0).str() != Some(session_path.as_str()) {
                return;
            }
            let location = parameters
                .child_value(1)
                .get::<HashMap<String, glib::Variant>>();
            if let Some(fix) = location.as_ref().and_then(Fix::from_portal) {
                on_fix(fix);
            }
        },
    );
    owner.subscription.replace(Some(subscription));
    drop(owner);

    // The Response signal can arrive before Start returns, so the request
    // path is predicted and watched first.
    let handle_token = token();
    let sender = bus
        .unique_name()
        .map(|name| name.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let request = format!("{PORTAL_PATH}/request/{sender}/{handle_token}");
    let mut responses = bus.receive_signal_parameters::<(u32, HashMap<String, glib::Variant>)>(
        Some(PORTAL),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&request),
        None,
        gio::DBusSignalFlags::NONE,
    );
    let options = glib::VariantDict::new(None);
    options.insert("handle_token", handle_token);
    bus.call_future(
        Some(PORTAL),
        PORTAL_PATH,
        LOCATION,
        "Start",
        Some(&glib::Variant::tuple_from_iter([
            glib::variant::ObjectPath::try_from(session)
                .map_err(|_| "unexpected portal reply".to_owned())?
                .to_variant(),
            "".to_variant(),
            options.end(),
        ])),
        None,
        gio::DBusCallFlags::NONE,
        -1,
    )
    .await
    .map_err(|err| err.to_string())?;
    match responses.next().await {
        Some(Ok((0, _))) => Ok(()),
        Some(Ok((1, _))) => Err("Location access was denied".to_owned()),
        _ => Err("Location is unavailable".to_owned()),
    }
}

pub async fn current(timeout_seconds: u32) -> Option<Fix> {
    let found: Rc<Cell<Option<Fix>>> = Rc::default();
    let tracker = {
        let found = found.clone();
        Tracker::new(move |fix| found.set(Some(fix)))
    };
    tracker.start(true, 0, 0);
    let mut waited = 0;
    let fix = loop {
        if let Some(fix) = found.get() {
            break Some(fix);
        }
        if waited >= timeout_seconds * 4 || !tracker.is_running() && waited > 4 {
            break None;
        }
        glib::timeout_future(std::time::Duration::from_millis(250)).await;
        waited += 1;
    };
    tracker.stop();
    fix
}

/// Whether a fix is inside or outside a place, or too unsure to say.
pub fn side(distance: f64, radius: f64, accuracy: f64) -> Option<bool> {
    let margin = accuracy.min(radius);
    if distance + margin <= radius {
        Some(true)
    } else if distance - margin > radius {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_waits_for_a_clear_answer() {
        assert_eq!(side(100.0, 250.0, 50.0), Some(true));
        assert_eq!(side(240.0, 250.0, 50.0), None);
        assert_eq!(side(400.0, 250.0, 50.0), Some(false));
        assert_eq!(side(400.0, 250.0, 1000.0), None);
        assert_eq!(side(600.0, 250.0, 1000.0), Some(false));
    }

    #[test]
    fn fix_reads_portal_keys() {
        let mut location = HashMap::new();
        location.insert("Latitude".to_owned(), 36.3.to_variant());
        location.insert("Longitude".to_owned(), (-94.2).to_variant());
        location.insert("Accuracy".to_owned(), (-1.0).to_variant());
        let fix = Fix::from_portal(&location).unwrap();
        assert_eq!(fix.accuracy, 0.0);
        assert_eq!(fix.latitude, 36.3);
    }
}
