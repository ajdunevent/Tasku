//! Evolution Data Server also fires the alarms of task lists it loads from
//! the same server, so those lists can be left out of its reminders.

use gio::prelude::*;

const BUS: &str = "org.gnome.evolution.dataserver.Sources5";
const MANAGER_PATH: &str = "/org/gnome/evolution/dataserver/SourceManager";
const SOURCE: &str = "org.gnome.evolution.dataserver.Source";
const WRITABLE: &str = "org.gnome.evolution.dataserver.Source.Writable";
const ALARMS: &str = "Alarms";
const INCLUDE_ME: &str = "IncludeMe";

struct Source {
    path: String,
    uid: String,
    data: String,
}

/// Host and unescaped path without a trailing slash.
fn location(host: &str, path: &str) -> (String, String) {
    let path = glib::Uri::unescape_string(path, None::<&str>)
        .map_or_else(|| path.to_owned(), |path| path.to_string());
    (
        host.to_ascii_lowercase(),
        path.trim_end_matches('/').to_owned(),
    )
}

fn url_location(url: &str) -> Option<(String, String)> {
    let uri = glib::Uri::parse(url, glib::UriFlags::ENCODED).ok()?;
    Some(location(uri.host()?.as_str(), uri.path().as_str()))
}

/// A task list source's server location, from its key file.
fn source_location(data: &str) -> Option<(String, String)> {
    let file = glib::KeyFile::new();
    file.load_from_data(data, glib::KeyFileFlags::NONE).ok()?;
    if !file.has_group("Task List") {
        return None;
    }
    let host = file.string("Authentication", "Host").ok()?;
    let path = file.string("WebDAV Backend", "ResourcePath").ok()?;
    Some(location(host.as_str(), path.as_str()))
}

fn included(data: &str) -> bool {
    let file = glib::KeyFile::new();
    file.load_from_data(data, glib::KeyFileFlags::NONE).is_err()
        || file.boolean(ALARMS, INCLUDE_ME).unwrap_or(true)
}

fn with_include(data: &str, include: bool) -> Option<String> {
    let file = glib::KeyFile::new();
    file.load_from_data(data, glib::KeyFileFlags::KEEP_COMMENTS)
        .ok()?;
    file.set_boolean(ALARMS, INCLUDE_ME, include);
    Some(file.to_data().to_string())
}

async fn sources(connection: &gio::DBusConnection) -> Result<Vec<Source>, glib::Error> {
    let reply = connection
        .call_future(
            Some(BUS),
            MANAGER_PATH,
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            None,
            Some(glib::VariantTy::new("(a{oa{sa{sv}}})").expect("type")),
            gio::DBusCallFlags::NONE,
            10_000,
        )
        .await?;
    let mut sources = Vec::new();
    for object in reply.child_value(0).iter() {
        let path = object.child_value(0).str().unwrap_or_default().to_owned();
        let mut properties = None;
        let mut writable = false;
        for interface in object.child_value(1).iter() {
            match interface.child_value(0).str() {
                Some(SOURCE) => properties = Some(interface.child_value(1)),
                Some(WRITABLE) => writable = true,
                _ => {}
            }
        }
        let (Some(properties), true) = (properties, writable) else {
            continue;
        };
        let dict = glib::VariantDict::new(Some(&properties));
        let (Some(uid), Some(data)) = (
            dict.lookup::<String>("UID").ok().flatten(),
            dict.lookup::<String>("Data").ok().flatten(),
        ) else {
            continue;
        };
        sources.push(Source { path, uid, data });
    }
    Ok(sources)
}

async fn write(connection: &gio::DBusConnection, source: &Source, data: String) {
    if let Err(err) = connection
        .call_future(
            Some(BUS),
            &source.path,
            WRITABLE,
            "Write",
            Some(&(data,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            10_000,
        )
        .await
    {
        log::warn!("Could not change reminders for {}: {err}", source.uid);
    }
}

/// Turns reminders off for task lists at `urls`, or back on for the sources
/// in `silenced` when `silence` is false. Returns the sources now silenced.
pub async fn apply(urls: &[String], silence: bool, silenced: &[String]) -> Vec<String> {
    let result = async {
        let connection = gio::bus_get_future(gio::BusType::Session).await?;
        let sources = sources(&connection).await?;
        let wanted: Vec<(String, String)> =
            urls.iter().filter_map(|url| url_location(url)).collect();
        let mut now = Vec::new();
        for source in &sources {
            let matched = silence
                && source_location(&source.data).is_some_and(|place| wanted.contains(&place));
            let was = silenced.contains(&source.uid);
            if matched {
                if included(&source.data)
                    && let Some(data) = with_include(&source.data, false)
                {
                    write(&connection, source, data).await;
                }
                now.push(source.uid.clone());
            } else if was
                && !included(&source.data)
                && let Some(data) = with_include(&source.data, true)
            {
                write(&connection, source, data).await;
            }
        }
        Ok::<_, glib::Error>(now)
    }
    .await;
    result.unwrap_or_else(|err| {
        log::debug!("Evolution Data Server sources unavailable: {err}");
        silenced.to_vec()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "[Data Source]\nDisplayName=Chores\nParent=abc\n\n\
        [Task List]\nBackendName=caldav\n\n\
        [Authentication]\nHost=Cloud.Example.org\nUser=aj\n\n\
        [WebDAV Backend]\nResourcePath=/remote.php/dav/calendars/aj/chores%20list/\n";

    #[test]
    fn matches_list_url() {
        assert_eq!(
            source_location(SOURCE),
            url_location("https://cloud.example.org/remote.php/dav/calendars/aj/chores%20list")
        );
        assert!(source_location(&SOURCE.replace("[Task List]", "[Calendar]")).is_none());
    }

    #[test]
    fn toggles_include_me() {
        assert!(included(SOURCE));
        let off = with_include(SOURCE, false).unwrap();
        assert!(!included(&off));
        assert!(off.contains("DisplayName=Chores"));
        assert!(included(&with_include(&off, true).unwrap()));
    }
}
