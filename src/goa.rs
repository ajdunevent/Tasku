//! CalDAV accounts from GNOME Online Accounts: WebDAV and Nextcloud accounts
//! with Calendar turned on.

use std::collections::HashMap;

use gio::prelude::*;
use glib::Variant;

const SERVICE: &str = "org.gnome.OnlineAccounts";
const PATH: &str = "/org/gnome/OnlineAccounts";
const ACCOUNT: &str = "org.gnome.OnlineAccounts.Account";
const CALENDAR: &str = "org.gnome.OnlineAccounts.Calendar";
const PASSWORD: &str = "org.gnome.OnlineAccounts.PasswordBased";
const PROVIDERS: [&str; 2] = ["owncloud", "webdav"];

#[derive(Clone, Debug, Default)]
pub struct GoaAccount {
    pub id: String,
    pub object_path: String,
    pub provider_name: String,
    pub presentation: String,
    pub identity: String,
    pub calendar_uri: String,
    pub accept_ssl_errors: bool,
    pub attention_needed: bool,
}

impl GoaAccount {
    /// The name Settings shows for the account.
    pub fn display_name(&self) -> &str {
        if self.presentation.is_empty() {
            &self.provider_name
        } else {
            &self.presentation
        }
    }
}

pub struct Credentials {
    pub url: String,
    pub username: String,
    pub password: String,
    pub accept_ssl_errors: bool,
}

/// `davs://` and `dav://` as GOA may give them, as HTTPS and HTTP.
fn http_url(uri: &str) -> String {
    let (scheme, rest) = uri.split_once("://").unwrap_or(("https", uri));
    let scheme = match scheme {
        "davs" => "https",
        "dav" => "http",
        other => other,
    };
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}://{host}{path}")
}

fn user_in(uri: &str) -> Option<String> {
    let rest = uri.split_once("://")?.1;
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    authority
        .rsplit_once('@')
        .map(|(user, _)| {
            glib::Uri::unescape_string(user, None::<&str>)
                .map_or(user.to_owned(), |u| u.to_string())
        })
        .filter(|user| !user.is_empty())
}

pub async fn accounts() -> Result<Vec<GoaAccount>, glib::Error> {
    let bus = gio::bus_get_future(gio::BusType::Session).await?;
    let reply = bus
        .call_future(
            Some(SERVICE),
            PATH,
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            None,
            Some(glib::VariantTy::new("(a{oa{sa{sv}}})").unwrap()),
            gio::DBusCallFlags::NONE,
            10_000,
        )
        .await?;
    let objects: HashMap<String, HashMap<String, HashMap<String, Variant>>> =
        reply.child_value(0).get().unwrap_or_default();
    let mut out = Vec::new();
    for (path, interfaces) in objects {
        let (Some(account), Some(calendar)) = (interfaces.get(ACCOUNT), interfaces.get(CALENDAR))
        else {
            continue;
        };
        let text = |map: &HashMap<String, Variant>, key: &str| {
            map.get(key)
                .and_then(|v| v.get::<String>())
                .unwrap_or_default()
        };
        let flag = |map: &HashMap<String, Variant>, key: &str| {
            map.get(key).and_then(|v| v.get::<bool>()).unwrap_or(false)
        };
        if !PROVIDERS.contains(&text(account, "ProviderType").as_str())
            || flag(account, "CalendarDisabled")
        {
            continue;
        }
        let uri = text(calendar, "Uri");
        if uri.is_empty() {
            continue;
        }
        out.push(GoaAccount {
            id: path.rsplit('/').next().unwrap_or(&path).to_owned(),
            object_path: path.clone(),
            provider_name: text(account, "ProviderName"),
            presentation: text(account, "PresentationIdentity"),
            identity: text(account, "Identity"),
            calendar_uri: uri,
            accept_ssl_errors: flag(calendar, "AcceptSslErrors"),
            attention_needed: flag(account, "AttentionNeeded"),
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

pub async fn credentials(goa_id: &str) -> Result<Credentials, String> {
    let accounts = accounts()
        .await
        .map_err(|e| format!("GNOME Online Accounts: {e}"))?;
    let account = accounts
        .into_iter()
        .find(|a| a.id == goa_id)
        .ok_or_else(|| {
            "The account is no longer in Online Accounts, or Calendar is off".to_owned()
        })?;
    if account.attention_needed {
        return Err("The account needs attention in Online Accounts".to_owned());
    }
    let bus = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|e| e.to_string())?;
    let reply = bus
        .call_future(
            Some(SERVICE),
            &account.object_path,
            PASSWORD,
            "GetPassword",
            Some(&(String::new(),).to_variant()),
            Some(glib::VariantTy::new("(s)").unwrap()),
            gio::DBusCallFlags::NONE,
            30_000,
        )
        .await
        .map_err(|e| format!("GNOME Online Accounts: {e}"))?;
    Ok(Credentials {
        url: http_url(&account.calendar_uri),
        username: user_in(&account.calendar_uri).unwrap_or(account.identity),
        password: reply.child_value(0).get::<String>().unwrap_or_default(),
        accept_ssl_errors: account.accept_ssl_errors,
    })
}

/// Opens Online Accounts in Settings.
pub async fn open_settings() {
    let panel = Variant::tuple_from_iter([
        "online-accounts".to_variant(),
        Vec::<Variant>::new().to_variant(),
    ]);
    let args = Variant::tuple_from_iter([
        "launch-panel".to_variant(),
        vec![Variant::from_variant(&panel)].to_variant(),
        glib::VariantDict::new(None).end(),
    ]);
    if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
        let _ = bus
            .call_future(
                Some("org.gnome.Settings"),
                "/org/gnome/Settings",
                "org.freedesktop.Application",
                "ActivateAction",
                Some(&args),
                None,
                gio::DBusCallFlags::NONE,
                10_000,
            )
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_users() {
        assert_eq!(
            http_url("davs://aj@cloud.example/remote.php/dav"),
            "https://cloud.example/remote.php/dav"
        );
        assert_eq!(
            http_url("https://cloud.example/dav/"),
            "https://cloud.example/dav/"
        );
        assert_eq!(
            user_in("davs://a%40b.c@host/remote.php/"),
            Some("a@b.c".into())
        );
        assert_eq!(user_in("https://host/x"), None);
    }
}
