//! Syncs every account once, or each `--account ID` given, and exits. `tasku-service` starts it, so the
//! network code and its memory never stay resident.

use std::os::fd::AsRawFd;

use chrono::Utc;

use tasku::caldav::Client;
use tasku::model::AccountKind;
use tasku::store::Store;
use tasku::tls::Trust;
use tasku::{goa, secrets, sync};

fn main() -> std::process::ExitCode {
    tasku::init_logging();
    let args: Vec<String> = std::env::args().collect();
    let only: Vec<i64> = args
        .windows(2)
        .filter(|pair| pair[0] == "--account")
        .filter_map(|pair| pair[1].parse().ok())
        .collect();

    let dir = glib::user_data_dir().join("tasku");
    let _ = std::fs::create_dir_all(&dir);
    let Ok(lock) = std::fs::File::create(dir.join("sync.lock")) else {
        return std::process::ExitCode::FAILURE;
    };
    // SAFETY: flock on a file descriptor this process owns.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        log::info!("Another sync is running");
        return std::process::ExitCode::SUCCESS;
    }

    let mut store = match Store::open_default() {
        Ok(store) => store,
        Err(err) => {
            log::error!("Could not open the task database: {err}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let context = glib::MainContext::default();
    rename_goa_accounts(&store, &context);
    let accounts = store.accounts().unwrap_or_default();
    for account in accounts
        .iter()
        .filter(|a| only.is_empty() || only.contains(&a.id))
    {
        let credentials = match account.kind {
            AccountKind::Goa => context
                .block_on(goa::credentials(&account.goa_id))
                .map(|c| {
                    let trust = if c.accept_ssl_errors {
                        Trust::Any
                    } else {
                        Trust::System
                    };
                    (c.url, c.username, c.password, trust)
                }),
            _ => context
                .block_on(secrets::lookup(account.id))
                .map(|password| {
                    (
                        account.url.clone(),
                        account.username.clone(),
                        password,
                        account
                            .certificate
                            .clone()
                            .map_or(Trust::System, Trust::Certificate),
                    )
                }),
        };
        let result = credentials.and_then(|(url, user, password, trust)| {
            let client = Client::new(&url, &user, &password, &trust);
            sync::sync_account(&mut store, &client, account)
        });
        let error = match &result {
            Ok(changed) => {
                log::info!("Synced {:?}, changes: {changed}", account.name);
                String::new()
            }
            Err(err) => {
                log::warn!("Could not sync {:?}: {err}", account.name);
                err.clone()
            }
        };
        if let Err(err) = store.set_account_result(account.id, Utc::now(), &error) {
            log::warn!("Could not record the sync result: {err}");
        }
    }
    std::process::ExitCode::SUCCESS
}

fn rename_goa_accounts(store: &Store, context: &glib::MainContext) {
    let accounts = store.accounts().unwrap_or_default();
    if !accounts.iter().any(|a| a.kind == AccountKind::Goa) {
        return;
    }
    let Ok(found) = context.block_on(goa::accounts()) else {
        return;
    };
    for account in accounts.iter().filter(|a| a.kind == AccountKind::Goa) {
        let Some(name) = found
            .iter()
            .find(|g| g.id == account.goa_id)
            .map(goa::GoaAccount::display_name)
        else {
            continue;
        };
        if !name.is_empty()
            && name != account.name
            && let Err(err) = store.set_account_name(account.id, name)
        {
            log::warn!("Could not rename {:?}: {err}", account.name);
        }
    }
}
