pub const DEFAULT_RADIUS: i32 = 250;

/// GEO values this close are taken as the same place.
const SAME_PLACE_DEGREES: f64 = 0.0001;

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub id: i64,
    pub uid: String,
    pub name: String,
    pub address: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Meters.
    pub radius: i32,
    pub icon: String,
    pub color: String,
}

impl Place {
    pub fn geo_uri(&self) -> String {
        format!("geo:{},{}", self.latitude, self.longitude)
    }

    pub fn new(name: &str, latitude: f64, longitude: f64) -> Self {
        Self {
            id: 0,
            uid: uuid::Uuid::new_v4().to_string(),
            name: name.to_owned(),
            address: String::new(),
            latitude,
            longitude,
            radius: DEFAULT_RADIUS,
            icon: String::new(),
            color: String::new(),
        }
    }

    pub fn display_name(&self) -> String {
        if !self.name.is_empty() {
            self.name.clone()
        } else if !self.address.is_empty() {
            self.address.clone()
        } else {
            format!("{:.5}, {:.5}", self.latitude, self.longitude)
        }
    }

    pub fn is_at(&self, latitude: f64, longitude: f64) -> bool {
        (self.latitude - latitude).abs() < SAME_PLACE_DEGREES
            && (self.longitude - longitude).abs() < SAME_PLACE_DEGREES
    }

    pub fn distance_to(&self, latitude: f64, longitude: f64) -> f64 {
        distance(self.latitude, self.longitude, latitude, longitude)
    }
}

/// Great-circle distance in meters.
pub fn distance(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const EARTH_RADIUS: f64 = 6_371_000.0;
    let (phi1, phi2) = (lat1.to_radians(), lat2.to_radians());
    let dphi = (lat2 - lat1).to_radians();
    let dlambda = (lon2 - lon1).to_radians();
    let a = (dphi / 2.0).sin().powi(2) + phi1.cos() * phi2.cos() * (dlambda / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS * a.sqrt().asin()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geofence {
    pub task_id: i64,
    pub place_id: i64,
    pub arrival: bool,
    pub departure: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_is_close_to_known_values() {
        let meters = distance(36.3729, -94.2088, 36.3729, -94.1988);
        assert!((meters - 895.0).abs() < 5.0, "{meters}");
        let place = Place::new("", 36.3729, -94.2088);
        assert!(place.is_at(36.37292, -94.20878));
        assert!(!place.is_at(36.3739, -94.2088));
    }
}
