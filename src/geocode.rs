//! Place search and address lookup through OpenStreetMap's Nominatim, which
//! asks for an identifying User-Agent and at most one request a second.

use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;

const SERVER: &str = "https://nominatim.openstreetmap.org";

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub address: String,
    pub latitude: f64,
    pub longitude: f64,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent(format!(
            "Tasku/{} (https://dev.dunevent.net/aj/Tasku)",
            crate::config::VERSION
        ))
        .build()
        .into()
}

fn language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
        .and_then(|value| {
            let code = value.split(['.', '@']).next()?.replace('_', "-");
            (code != "C" && code != "POSIX").then_some(code)
        })
        .unwrap_or_else(|| "en".to_owned())
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            b' ' => "+".to_owned(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn get(path: &str) -> Result<String, String> {
    agent()
        .get(&format!("{SERVER}{path}"))
        .header("Accept-Language", language())
        .call()
        .map_err(|err| err.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|err| err.to_string())
}

fn split_name(display: &str) -> (String, String) {
    let parts: Vec<&str> = display.split(", ").collect();
    let take = if parts.len() > 2 && parts[0].chars().all(|c| c.is_ascii_digit()) {
        2
    } else {
        1
    };
    let take = take.min(parts.len());
    (parts[..take].join(" "), parts[take..].join(", "))
}

fn found(display: &str, latitude: Option<f64>, longitude: Option<f64>) -> Option<Found> {
    let (name, address) = split_name(display);
    Some(Found {
        name,
        address,
        latitude: latitude?,
        longitude: longitude?,
    })
}

fn parse_search(xml: &str) -> Vec<Found> {
    let mut reader = Reader::from_str(xml);
    let mut results = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element))
                if element.local_name().as_ref() == "place" =>
            {
                let (mut display, mut latitude, mut longitude) = (String::new(), None, None);
                for attribute in element.attributes().flatten() {
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                    match attribute.key.local_name().as_ref() {
                        "display_name" => display = value,
                        "lat" => latitude = value.parse().ok(),
                        "lon" => longitude = value.parse().ok(),
                        _ => {}
                    }
                }
                results.extend(found(&display, latitude, longitude));
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    results
}

fn parse_reverse(xml: &str) -> Option<Found> {
    let mut reader = Reader::from_str(xml);
    let (mut latitude, mut longitude) = (None, None);
    let mut in_result = false;
    let mut display = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) if element.local_name().as_ref() == "result" => {
                in_result = true;
                for attribute in element.attributes().flatten() {
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                    match attribute.key.local_name().as_ref() {
                        "lat" => latitude = value.parse().ok(),
                        "lon" => longitude = value.parse().ok(),
                        _ => {}
                    }
                }
            }
            Ok(Event::Text(text)) if in_result => display.push_str(&text),
            Ok(Event::GeneralRef(entity)) if in_result => {
                let resolved = match &*entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => entity.resolve_char_ref().ok().flatten(),
                };
                display.extend(resolved);
            }
            Ok(Event::End(element)) if element.local_name().as_ref() == "result" => {
                in_result = false;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    found(&display, latitude, longitude)
}

pub fn search(query: &str, near: Option<(f64, f64)>) -> Result<Vec<Found>, String> {
    let mut path = format!("/search?format=xml&limit=8&q={}", encode(query));
    if let Some((latitude, longitude)) = near {
        path.push_str(&format!(
            "&viewbox={:.4},{:.4},{:.4},{:.4}",
            longitude - 0.5,
            latitude + 0.5,
            longitude + 0.5,
            latitude - 0.5
        ));
    }
    get(&path).map(|xml| parse_search(&xml))
}

pub fn reverse(latitude: f64, longitude: f64) -> Result<Option<Found>, String> {
    get(&format!(
        "/reverse?format=xml&zoom=18&lat={latitude:.6}&lon={longitude:.6}"
    ))
    .map(|xml| parse_reverse(&xml))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_search_results() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8" ?>
<searchresults timestamp="x" querystring="q">
<place place_id="1" lat="36.3729" lon="-94.2088" display_name="Walmart Museum, 105, North Main Street, Bentonville, Benton County, Arkansas, 72712, United States" class="tourism" type="museum"/>
<place place_id="2" lat="36.37" lon="-94.21" display_name="Ben &amp; Jerry&apos;s, Bentonville"/>
</searchresults>"#;
        let results = parse_search(xml);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].name, "Walmart Museum");
        assert!(results[0].address.starts_with("105, North Main Street"));
        assert_eq!(results[0].latitude, 36.3729);
        assert_eq!(results[1].name, "Ben & Jerry's");
    }

    #[test]
    fn reads_reverse_result() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8" ?>
<reversegeocode timestamp="x" querystring="q">
<result place_id="9" lat="36.372" lon="-94.208">105, North Main Street, Bentonville, Arkansas, 72712, United States</result>
<addressparts><house_number>105</house_number></addressparts>
</reversegeocode>"#;
        let found = parse_reverse(xml).unwrap();
        assert_eq!(found.name, "105 North Main Street");
        assert_eq!(found.address, "Bentonville, Arkansas, 72712, United States");
        assert_eq!(found.longitude, -94.208);
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(encode("Ben & Jerry's"), "Ben+%26+Jerry%27s");
    }

    #[test]
    #[ignore]
    fn live_lookup() {
        let results = search("Walmart Museum Bentonville", None).unwrap();
        eprintln!("{results:?}");
        assert!(!results.is_empty());
        let found = reverse(results[0].latitude, results[0].longitude).unwrap();
        eprintln!("{found:?}");
        assert!(found.is_some());
    }
}
