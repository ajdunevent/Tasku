//! Account passwords in the keyring; the Secret portal inside Flatpak.

use crate::config::APP_ID;

fn attributes(account: i64) -> [(&'static str, String); 2] {
    [
        ("service", APP_ID.to_owned()),
        ("account", account.to_string()),
    ]
}

fn attrs<'a>(pairs: &'a [(&'static str, String); 2]) -> [(&'static str, &'a str); 2] {
    [
        (pairs[0].0, pairs[0].1.as_str()),
        (pairs[1].0, pairs[1].1.as_str()),
    ]
}

pub async fn store(account: i64, name: &str, password: &str) -> Result<(), String> {
    let keyring = oo7::Keyring::new().await.map_err(|e| e.to_string())?;
    let pairs = attributes(account);
    keyring
        .create_item(
            &format!("Tasku: {name}"),
            &attrs(&pairs),
            password.as_bytes().to_vec(),
            true,
        )
        .await
        .map_err(|e| e.to_string())
}

fn unreadable(err: oo7::Error) -> String {
    log::warn!("Keyring: {err}");
    "The password could not be read from the keyring".to_owned()
}

pub async fn lookup(account: i64) -> Result<String, String> {
    let keyring = oo7::Keyring::new().await.map_err(unreadable)?;
    let pairs = attributes(account);
    let items = keyring
        .search_items(&attrs(&pairs))
        .await
        .map_err(unreadable)?;
    let item = items
        .first()
        .ok_or_else(|| "The password is missing from the keyring".to_owned())?;
    let secret = item.secret().await.map_err(unreadable)?;
    String::from_utf8(secret.to_vec()).map_err(|_| "The stored password is not text".to_owned())
}

pub async fn remove(account: i64) -> Result<(), String> {
    let keyring = oo7::Keyring::new().await.map_err(|e| e.to_string())?;
    let pairs = attributes(account);
    keyring
        .delete(&attrs(&pairs))
        .await
        .map_err(|e| e.to_string())
}
