//! A small blocking CalDAV client: discovery, task lists, and the objects in
//! them.

use std::time::Duration;

use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use ureq::http::{Method, Request};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{Connector, TcpConnector};

use crate::tls::{PinnedConnector, Trust};

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const CS: &str = "http://calendarserver.org/ns/";
const APPLE: &str = "http://apple.com/ns/ical/";
const TASKS: &str = "http://org.tasks/ns/";

#[derive(Debug)]
pub enum Error {
    /// The server refused the user name or password.
    Auth,
    Network(String),
    Http(u16, String),
    /// The server's answer was not what CalDAV allows.
    Protocol(String),
    /// The server's certificate is not one the account trusts.
    Untrusted,
}

/// How [`Error::Untrusted`] reads, as kept in an account's last error.
pub const UNTRUSTED: &str = "The server’s certificate is not trusted";

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth => f.write_str("The user name or password was not accepted"),
            Self::Network(message) => write!(f, "{message}"),
            Self::Http(status, url) => write!(f, "The server answered {status} for {url}"),
            Self::Protocol(message) => write!(f, "{message}"),
            Self::Untrusted => f.write_str(UNTRUSTED),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq)]
pub struct Calendar {
    pub url: String,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub ctag: Option<String>,
    pub read_only: bool,
}

#[derive(Debug)]
pub enum Put {
    Stored {
        etag: Option<String>,
    },
    /// The object changed on the server since its etag.
    Conflict,
}

/// An XML element with namespace-resolved names.
#[derive(Debug, Default)]
struct Element {
    ns: String,
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<Element>,
}

impl Element {
    fn is(&self, ns: &str, name: &str) -> bool {
        self.ns == ns && self.name == name
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn child(&self, ns: &str, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.is(ns, name))
    }

    fn find_all<'a>(&'a self, ns: &str, name: &str, out: &mut Vec<&'a Element>) {
        for child in &self.children {
            if child.is(ns, name) {
                out.push(child);
            }
            child.find_all(ns, name, out);
        }
    }

    fn descendant(&self, ns: &str, name: &str) -> Option<&Element> {
        let mut found = Vec::new();
        self.find_all(ns, name, &mut found);
        found.into_iter().next()
    }
}

fn parse_xml(text: &str) -> Result<Element> {
    let mut reader = NsReader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut stack = vec![Element::default()];
    let resolve = |result: ResolveResult| match result {
        ResolveResult::Bound(ns) => ns.as_ref().to_owned(),
        _ => String::new(),
    };
    let attrs = |start: &quick_xml::events::BytesStart| -> Vec<(String, String)> {
        start
            .attributes()
            .flatten()
            .map(|a| (a.key.local_name().as_ref().to_owned(), a.value.to_string()))
            .collect()
    };
    loop {
        match reader.read_resolved_event() {
            Ok((ns, Event::Start(start))) => stack.push(Element {
                ns: resolve(ns),
                name: start.local_name().as_ref().to_owned(),
                attrs: attrs(&start),
                ..Default::default()
            }),
            Ok((ns, Event::Empty(start))) => {
                let element = Element {
                    ns: resolve(ns),
                    name: start.local_name().as_ref().to_owned(),
                    attrs: attrs(&start),
                    ..Default::default()
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(element);
                }
            }
            Ok((_, Event::Text(text))) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&text);
                }
            }
            Ok((_, Event::CData(data))) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&data);
                }
            }
            Ok((_, Event::GeneralRef(entity))) => {
                if let Some(current) = stack.last_mut() {
                    let resolved = match &*entity {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        _ => entity.resolve_char_ref().ok().flatten(),
                    };
                    if let Some(resolved) = resolved {
                        current.text.push(resolved);
                    }
                }
            }
            Ok((_, Event::End(_))) => {
                let done = stack.pop().unwrap_or_default();
                match stack.last_mut() {
                    Some(parent) => parent.children.push(done),
                    None => return Ok(done),
                }
            }
            Ok((_, Event::Eof)) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(Error::Protocol(format!(
                    "Unreadable XML from the server: {err}"
                )));
            }
        }
    }
    let mut root = stack.into_iter().next().unwrap_or_default();
    Ok(root.children.pop().unwrap_or_default())
}

fn escape_xml(text: &str) -> String {
    quick_xml::escape::escape(text).into_owned()
}

/// One `response` of a multistatus: its href and the properties found.
struct Found<'a> {
    href: String,
    props: Vec<&'a Element>,
}

fn responses(root: &Element) -> Vec<Found<'_>> {
    let mut out = Vec::new();
    let mut list = Vec::new();
    root.find_all(DAV, "response", &mut list);
    for response in list {
        let Some(href) = response.child(DAV, "href") else {
            continue;
        };
        let mut props = Vec::new();
        for propstat in response.children.iter().filter(|c| c.is(DAV, "propstat")) {
            let ok = propstat
                .child(DAV, "status")
                .is_none_or(|status| status.text.contains(" 200"));
            if let (true, Some(prop)) = (ok, propstat.child(DAV, "prop")) {
                props.extend(prop.children.iter());
            }
        }
        out.push(Found {
            href: href.text.trim().to_owned(),
            props,
        });
    }
    out
}

impl Found<'_> {
    fn prop(&self, ns: &str, name: &str) -> Option<&Element> {
        self.props.iter().copied().find(|p| p.is(ns, name))
    }
}

/// `#RRGGBB` from Apple's `#RRGGBBAA` or similar.
fn normalize_color(value: &str) -> String {
    let value = value.trim();
    if value.starts_with('#')
        && value.len() >= 7
        && value[1..7].chars().all(|c| c.is_ascii_hexdigit())
    {
        value[..7].to_ascii_lowercase()
    } else {
        String::new()
    }
}

pub struct Client {
    agent: ureq::Agent,
    auth: String,
    base: String,
}

fn origin(url: &str) -> &str {
    let after_scheme = url.find("://").map_or(0, |i| i + 3);
    match url[after_scheme..].find('/') {
        Some(i) => &url[..after_scheme + i],
        None => url,
    }
}

/// `href` resolved against `base`, as the server may send paths or URLs.
pub fn resolve(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_owned();
    }
    if href.starts_with('/') {
        return format!("{}{href}", origin(base));
    }
    let dir = match base.rfind('/') {
        Some(i) if i >= origin(base).len() => &base[..=i],
        _ => return format!("{}/{href}", origin(base)),
    };
    format!("{dir}{href}")
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

struct Reply {
    status: u16,
    etag: Option<String>,
    body: String,
}

impl Client {
    pub fn new(url: &str, user: &str, password: &str, trust: &Trust) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .disable_verification(*trust == Trust::Any)
            .build();
        let config = ureq::Agent::config_builder()
            .allow_non_standard_methods(true)
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(format!("Tasku/{}", crate::config::VERSION))
            .tls_config(tls)
            .build();
        let agent = match trust {
            Trust::Certificate(certificate) => match PinnedConnector::new(certificate.clone()) {
                Ok(pinned) => ureq::Agent::with_parts(
                    config,
                    TcpConnector::default().chain(pinned),
                    DefaultResolver::default(),
                ),
                Err(err) => {
                    log::warn!("Could not set up the trusted certificate: {err}");
                    config.into()
                }
            },
            _ => config.into(),
        };
        Self {
            agent,
            auth: format!("Basic {}", base64(format!("{user}:{password}").as_bytes())),
            base: url.trim().to_owned(),
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn send(
        &self,
        method: &str,
        url: &str,
        depth: Option<&str>,
        body: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Result<Reply> {
        let mut url = url.to_owned();
        for _ in 0..5 {
            let mut builder = Request::builder()
                .method(
                    Method::from_bytes(method.as_bytes())
                        .map_err(|e| Error::Protocol(e.to_string()))?,
                )
                .uri(&url)
                .header("Authorization", &self.auth);
            if let Some(depth) = depth {
                builder = builder.header("Depth", depth);
            }
            if body.is_some()
                && !headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            {
                builder = builder.header("Content-Type", "application/xml; charset=utf-8");
            }
            for (key, value) in headers {
                builder = builder.header(*key, *value);
            }
            let request = builder
                .body(body.unwrap_or("").to_owned())
                .map_err(|e| Error::Protocol(e.to_string()))?;
            let response = self.agent.run(request).map_err(|e| {
                if crate::tls::is_untrusted(&e) {
                    Error::Untrusted
                } else {
                    Error::Network(e.to_string())
                }
            })?;
            let status = response.status().as_u16();
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            if matches!(status, 301 | 302 | 307 | 308)
                && let Some(location) = header("location")
            {
                url = resolve(&url, &location);
                continue;
            }
            let etag = header("etag");
            let body = response
                .into_body()
                .with_config()
                .limit(64 * 1024 * 1024)
                .read_to_string()
                .map_err(|e| Error::Network(e.to_string()))?;
            if status == 401 {
                return Err(Error::Auth);
            }
            return Ok(Reply { status, etag, body });
        }
        Err(Error::Protocol(format!("Too many redirects from {url}")))
    }

    fn propfind(&self, url: &str, depth: &str, props: &str) -> Result<Element> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <d:propfind xmlns:d=\"DAV:\" xmlns:c=\"{CALDAV}\" xmlns:cs=\"{CS}\" xmlns:a=\"{APPLE}\" \
             xmlns:t=\"{TASKS}\"><d:prop>{props}</d:prop></d:propfind>"
        );
        let reply = self.send("PROPFIND", url, Some(depth), Some(&body), &[])?;
        if reply.status != 207 {
            return Err(Error::Http(reply.status, url.to_owned()));
        }
        parse_xml(&reply.body)
    }

    fn principal_at(&self, url: &str) -> Option<String> {
        let root = self
            .propfind(url, "0", "<d:current-user-principal/>")
            .ok()?;
        let href = root
            .descendant(DAV, "current-user-principal")?
            .child(DAV, "href")?;
        Some(resolve(url, href.text.trim()))
    }

    /// The collection holding the user's calendars.
    pub fn discover(&self) -> Result<String> {
        let base = if self.base.contains("://") {
            self.base.clone()
        } else {
            format!("https://{}", self.base)
        };
        let principal = self
            .principal_at(&base)
            .or_else(|| self.principal_at(&resolve(&base, "/.well-known/caldav")))
            .unwrap_or_else(|| base.clone());
        let root = self.propfind(&principal, "0", "<c:calendar-home-set/>")?;
        let home = root
            .descendant(CALDAV, "calendar-home-set")
            .and_then(|set| set.child(DAV, "href"))
            .map(|href| resolve(&principal, href.text.trim()));
        match home {
            Some(home) => Ok(home),
            None => {
                // Some servers are given as the calendar home itself.
                self.calendars(&base).map(|_| base.clone()).map_err(|_| {
                    Error::Protocol("No calendars were found at this address".to_owned())
                })
            }
        }
    }

    /// The task lists in `home`.
    pub fn calendars(&self, home: &str) -> Result<Vec<Calendar>> {
        let root = self.propfind(
            home,
            "1",
            "<d:resourcetype/><d:displayname/><cs:getctag/><a:calendar-color/><t:x-calendar-icon/>\
             <c:supported-calendar-component-set/><d:current-user-privilege-set/>",
        )?;
        let mut out = Vec::new();
        for found in responses(&root) {
            let is_calendar = found
                .prop(DAV, "resourcetype")
                .is_some_and(|rt| rt.child(CALDAV, "calendar").is_some());
            if !is_calendar {
                continue;
            }
            let supports_tasks = found
                .prop(CALDAV, "supported-calendar-component-set")
                .is_none_or(|set| {
                    let names = component_names(set);
                    names.is_empty() || names.iter().any(|name| name.eq_ignore_ascii_case("VTODO"))
                });
            if !supports_tasks {
                continue;
            }
            let read_only = found
                .prop(DAV, "current-user-privilege-set")
                .is_some_and(|set| {
                    let mut privileges = Vec::new();
                    set.find_all(DAV, "privilege", &mut privileges);
                    !privileges.iter().any(|p| {
                        p.child(DAV, "write").is_some()
                            || p.child(DAV, "write-content").is_some()
                            || p.child(DAV, "all").is_some()
                    })
                });
            let url = resolve(home, &found.href);
            let name = found
                .prop(DAV, "displayname")
                .map(|n| n.text.trim().to_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| {
                    url.trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or("Tasks")
                        .to_owned()
                });
            out.push(Calendar {
                url,
                name,
                color: found
                    .prop(APPLE, "calendar-color")
                    .map(|c| normalize_color(&c.text))
                    .unwrap_or_default(),
                icon: found
                    .prop(TASKS, "x-calendar-icon")
                    .map(|i| i.text.trim().to_owned())
                    .unwrap_or_default(),
                ctag: found
                    .prop(CS, "getctag")
                    .map(|c| c.text.trim().to_owned())
                    .filter(|c| !c.is_empty()),
                read_only,
            });
        }
        Ok(out)
    }

    /// The href and etag of every task in a list.
    pub fn etags(&self, calendar: &str) -> Result<Vec<(String, String)>> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"{CALDAV}\">\
             <d:prop><d:getetag/></d:prop>\
             <c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VTODO\"/></c:comp-filter></c:filter>\
             </c:calendar-query>"
        );
        let reply = self.send("REPORT", calendar, Some("1"), Some(&body), &[])?;
        if reply.status != 207 {
            return Err(Error::Http(reply.status, calendar.to_owned()));
        }
        let root = parse_xml(&reply.body)?;
        Ok(responses(&root)
            .into_iter()
            .filter_map(|found| {
                let etag = found.prop(DAV, "getetag")?.text.trim().to_owned();
                let href = resolve(calendar, &found.href);
                (href.trim_end_matches('/') != calendar.trim_end_matches('/'))
                    .then_some((href, etag))
            })
            .collect())
    }

    /// The objects at `hrefs`, with their etags.
    pub fn multiget(
        &self,
        calendar: &str,
        hrefs: &[String],
    ) -> Result<Vec<(String, String, String)>> {
        if hrefs.is_empty() {
            return Ok(Vec::new());
        }
        let mut list = String::new();
        for href in hrefs {
            let path = href.strip_prefix(origin(href)).unwrap_or(href);
            list.push_str(&format!("<d:href>{}</d:href>", escape_xml(path)));
        }
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <c:calendar-multiget xmlns:d=\"DAV:\" xmlns:c=\"{CALDAV}\">\
             <d:prop><d:getetag/><c:calendar-data/></d:prop>{list}</c:calendar-multiget>"
        );
        let reply = self.send("REPORT", calendar, Some("1"), Some(&body), &[])?;
        if reply.status != 207 {
            return Err(Error::Http(reply.status, calendar.to_owned()));
        }
        let root = parse_xml(&reply.body)?;
        Ok(responses(&root)
            .into_iter()
            .filter_map(|found| {
                let etag = found.prop(DAV, "getetag")?.text.trim().to_owned();
                let data = found.prop(CALDAV, "calendar-data")?.text.clone();
                Some((resolve(calendar, &found.href), etag, data))
            })
            .collect())
    }

    /// Stores an object. A new one is only created if nothing is there; an
    /// existing one only if it still has `etag`.
    pub fn put(&self, href: &str, data: &str, etag: Option<&str>) -> Result<Put> {
        let condition = match etag {
            Some(etag) => ("If-Match", etag),
            None => ("If-None-Match", "*"),
        };
        let reply = self.send(
            "PUT",
            href,
            None,
            Some(data),
            &[("Content-Type", "text/calendar; charset=utf-8"), condition],
        )?;
        match reply.status {
            200..=299 => Ok(Put::Stored { etag: reply.etag }),
            412 => Ok(Put::Conflict),
            status => Err(Error::Http(status, href.to_owned())),
        }
    }

    /// Deletes an object or collection. One already gone counts as deleted.
    pub fn delete(&self, href: &str, etag: Option<&str>) -> Result<bool> {
        let headers: Vec<(&str, &str)> = etag.map(|etag| ("If-Match", etag)).into_iter().collect();
        let reply = self.send("DELETE", href, None, None, &headers)?;
        match reply.status {
            200..=299 | 404 | 410 => Ok(true),
            412 => Ok(false),
            status => Err(Error::Http(status, href.to_owned())),
        }
    }

    fn props_xml(name: &str, color: &str, icon: &str) -> String {
        let mut props = format!("<d:displayname>{}</d:displayname>", escape_xml(name));
        if !color.is_empty() {
            props.push_str(&format!(
                "<a:calendar-color>{}ff</a:calendar-color>",
                escape_xml(color)
            ));
        }
        if !icon.is_empty() {
            props.push_str(&format!(
                "<t:x-calendar-icon>{}</t:x-calendar-icon>",
                escape_xml(icon)
            ));
        }
        props
    }

    /// Some servers refuse dead properties in MKCALENDAR, so the icon follows in a PROPPATCH.
    pub fn mkcalendar(&self, url: &str, name: &str, color: &str, icon: &str) -> Result<()> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <c:mkcalendar xmlns:d=\"DAV:\" xmlns:c=\"{CALDAV}\" xmlns:a=\"{APPLE}\"><d:set><d:prop>{}\
             <c:supported-calendar-component-set><c:comp name=\"VTODO\"/></c:supported-calendar-component-set>\
             </d:prop></d:set></c:mkcalendar>",
            Self::props_xml(name, color, "")
        );
        let reply = self.send("MKCALENDAR", url, None, Some(&body), &[])?;
        match reply.status {
            200..=299 if icon.is_empty() => Ok(()),
            200..=299 => self.proppatch(url, name, color, icon),
            status => Err(Error::Http(status, url.to_owned())),
        }
    }

    pub fn proppatch(&self, url: &str, name: &str, color: &str, icon: &str) -> Result<()> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <d:propertyupdate xmlns:d=\"DAV:\" xmlns:a=\"{APPLE}\" xmlns:t=\"{TASKS}\">\
             <d:set><d:prop>{}</d:prop></d:set></d:propertyupdate>",
            Self::props_xml(name, color, icon)
        );
        let reply = self.send("PROPPATCH", url, None, Some(&body), &[])?;
        match reply.status {
            200..=299 => Ok(()),
            status => Err(Error::Http(status, url.to_owned())),
        }
    }
}

fn component_names(set: &Element) -> Vec<String> {
    set.children
        .iter()
        .filter(|c| c.is(CALDAV, "comp"))
        .filter_map(|c| c.attr("name").map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_hrefs() {
        assert_eq!(
            resolve("https://h.example/a/b/", "/c/d.ics"),
            "https://h.example/c/d.ics"
        );
        assert_eq!(
            resolve("https://h.example/a/b/", "d.ics"),
            "https://h.example/a/b/d.ics"
        );
        assert_eq!(
            resolve("https://h.example/a/b/", "https://o.example/x"),
            "https://o.example/x"
        );
        assert_eq!(
            resolve("https://h.example", "/.well-known/caldav"),
            "https://h.example/.well-known/caldav"
        );
    }

    #[test]
    fn reads_multistatus() {
        let xml = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav" xmlns:A="http://apple.com/ns/ical/">
 <D:response><D:href>/cal/tasks/</D:href>
  <D:propstat><D:prop><D:resourcetype><D:collection/><C:calendar/></D:resourcetype>
   <D:displayname>Errands &amp; more</D:displayname><A:calendar-color>#33D17AFF</A:calendar-color>
  </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
  <D:propstat><D:prop><C:supported-calendar-component-set/></D:prop><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat>
 </D:response>
 <D:response><D:href>/cal/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
</D:multistatus>"#;
        let root = parse_xml(xml).unwrap();
        let found = responses(&root);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].href, "/cal/tasks/");
        assert_eq!(
            found[0].prop(DAV, "displayname").unwrap().text,
            "Errands & more"
        );
        assert_eq!(
            normalize_color(&found[0].prop(APPLE, "calendar-color").unwrap().text),
            "#33d17a"
        );
        assert!(
            found[0]
                .prop(CALDAV, "supported-calendar-component-set")
                .is_none()
        );
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b"aj:secret"), "YWo6c2VjcmV0");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
    }
}
