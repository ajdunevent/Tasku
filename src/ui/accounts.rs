use std::rc::Rc;

use adw::prelude::*;
use chrono::Utc;
use gettextrs::gettext;
use gtk::gio;

use tasku::dates;
use tasku::model::{Account, AccountKind, When};
use tasku::tls::{self, Trust};
use tasku::{caldav, goa, secrets, sync};

use super::dialogs::{self, dialog_shell};
use super::service_link;
use super::window::Window;

type Fill = Rc<Box<dyn Fn()>>;

const TASKS_ORG_URL: &str = "https://caldav.tasks.org";

fn status(account: &Account) -> String {
    if !account.last_error.is_empty() {
        return account.last_error.clone();
    }
    match account.last_sync {
        Some(time) => gettext("Synced {when}")
            .replace("{when}", &dates::format_when(When::Time(time), Utc::now())),
        None => gettext("Not synced yet"),
    }
}

fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url)
        .to_owned()
}

/// The fingerprint in two lines of 16 bytes, so it doesn't wrap mid-byte.
fn fingerprint_lines(der: &[u8]) -> String {
    let print = tls::fingerprint(der);
    let (first, second) = print.split_at(16 * 3);
    format!("{}\n{second}", first.trim_end_matches(':'))
}

/// Asks whether to trust the certificate `host` presented, showing the one
/// trusted before when it changed.
async fn ask_trust(
    parent: &gtk::Widget,
    host: &str,
    certificate: &[u8],
    old: Option<&[u8]>,
) -> bool {
    let mut body = match old {
        Some(_) => gettext(
            "The certificate of {host} has changed since you trusted it. Trust the new one only if you know why it changed.",
        ),
        None => gettext(
            "{host} uses a certificate this device doesn’t trust. Trust it only if its fingerprint matches the one on your server.",
        ),
    }
    .replace("{host}", host);
    if let Some(old) = old {
        body.push_str("\n\n");
        body.push_str(&gettext("Previous SHA-256 fingerprint:"));
        body.push('\n');
        body.push_str(&fingerprint_lines(old));
    }
    body.push_str("\n\n");
    body.push_str(&gettext("SHA-256 fingerprint:"));
    body.push('\n');
    body.push_str(&fingerprint_lines(certificate));
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Trust This Certificate?"))
        .body(body)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("trust", &gettext("_Trust Certificate"));
    dialog.set_response_appearance("trust", adw::ResponseAppearance::Destructive);
    dialog.choose_future(Some(parent)).await == "trust"
}

/// Fetches and asks about the certificate of a server whose certificate
/// was refused; the trusted certificate, if the user trusts it.
async fn review_certificate(
    parent: &gtk::Widget,
    url: &str,
    old: Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let fetch = url.to_owned();
    let certificate = gio::spawn_blocking(move || tls::server_certificate(&fetch))
        .await
        .ok()
        .flatten()?;
    ask_trust(parent, &host_of(url), &certificate, old.as_deref())
        .await
        .then_some(certificate)
}

fn kind_name(kind: AccountKind) -> String {
    match kind {
        AccountKind::TasksOrg => gettext("Tasks.org"),
        AccountKind::CalDav => gettext("CalDAV"),
        AccountKind::Goa => gettext("Online Accounts"),
    }
}

pub fn page(window: &Rc<Window>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .name("accounts")
        .title(gettext("Accounts"))
        .icon_name("network-server-symbolic")
        .build();

    let accounts = adw::PreferencesGroup::builder()
        .title(gettext("Accounts"))
        .build();
    let rows: Rc<std::cell::RefCell<Vec<gtk::Widget>>> = Rc::default();
    let add_local = adw::ActionRow::builder()
        .title(gettext("On This Device"))
        .subtitle(gettext("Lists kept only on this device"))
        .activatable(true)
        .build();
    add_local.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));

    let fill: Fill = {
        let window = Rc::downgrade(window);
        let accounts_group = accounts.clone();
        let rows = rows.clone();
        let add_local = add_local.clone();
        Rc::new_cyclic(|fill: &std::rc::Weak<Box<dyn Fn()>>| {
            let fill = fill.clone();
            Box::new(move || {
                let Some(window) = window.upgrade() else {
                    return;
                };
                for row in rows.take() {
                    accounts_group.remove(&row);
                }
                let list = window.accounts.borrow().clone();
                let local = window.settings.boolean("local-account");
                add_local.set_visible(!local);
                if local {
                    let row = local_row(&window, fill.clone());
                    accounts_group.add(&row);
                    rows.borrow_mut().push(row.upcast());
                }
                if list.is_empty() && !local {
                    let row = adw::ActionRow::builder()
                        .title(gettext("No accounts"))
                        .css_classes(["dim-label"])
                        .build();
                    accounts_group.add(&row);
                    rows.borrow_mut().push(row.upcast());
                }
                for account in list.iter().cloned() {
                    let row = adw::ActionRow::builder()
                        .title(glib::markup_escape_text(&account.name).as_str())
                        .subtitle(
                            glib::markup_escape_text(&format!(
                                "{} · {}",
                                kind_name(account.kind),
                                status(&account)
                            ))
                            .as_str(),
                        )
                        .build();
                    if account.kind != AccountKind::Goa && account.last_error == caldav::UNTRUSTED {
                        let review = gtk::Button::builder()
                            .label(gettext("Review"))
                            .tooltip_text(gettext("Review the Server’s Certificate"))
                            .valign(gtk::Align::Center)
                            .build();
                        let weak = Rc::downgrade(&window);
                        let fill = fill.clone();
                        let account = account.clone();
                        review.connect_clicked(move |button| {
                            let weak = weak.clone();
                            let fill = fill.clone();
                            let account = account.clone();
                            let button = button.clone();
                            glib::spawn_future_local(async move {
                                let Some(certificate) = review_certificate(
                                    button.upcast_ref(),
                                    &account.url,
                                    account.certificate.clone(),
                                )
                                .await
                                else {
                                    return;
                                };
                                let Some(window) = weak.upgrade() else { return };
                                if let Err(err) = window
                                    .store
                                    .borrow()
                                    .set_account_certificate(account.id, &certificate)
                                {
                                    log::warn!("Could not trust the certificate: {err}");
                                }
                                window.changed();
                                service_link::sync();
                                if let Some(fill) = fill.upgrade() {
                                    fill();
                                }
                            });
                        });
                        row.add_suffix(&review);
                    }
                    let remove = gtk::Button::builder()
                        .icon_name("user-trash-symbolic")
                        .tooltip_text(gettext("Remove Account"))
                        .valign(gtk::Align::Center)
                        .css_classes(["flat"])
                        .build();
                    let weak = Rc::downgrade(&window);
                    let fill = fill.clone();
                    remove.connect_clicked(move |button| {
                        let weak = weak.clone();
                        let fill = fill.clone();
                        let account = account.clone();
                        dialogs::confirm(
                            button,
                            &gettext("Remove “{}”?").replace("{}", &account.name),
                            &gettext("Its lists and tasks are removed from this device. They stay on the server."),
                            &gettext("_Remove"),
                            move || {
                                let Some(window) = weak.upgrade() else { return };
                                if let Err(err) = window.store.borrow().delete_account(account.id) {
                                    log::warn!("Could not remove the account: {err}");
                                }
                                let id = account.id;
                                glib::spawn_future_local(async move {
                                    let _ = secrets::remove(id).await;
                                });
                                window.changed();
                                if let Some(fill) = fill.upgrade() {
                                    fill();
                                }
                            },
                        );
                    });
                    row.add_suffix(&remove);
                    accounts_group.add(&row);
                    rows.borrow_mut().push(row.upcast());
                }
            }) as Box<dyn Fn()>
        })
    };
    fill();

    let add_group = adw::PreferencesGroup::builder()
        .title(gettext("Add an Account"))
        .build();
    let goa_row = adw::ActionRow::builder()
        .title(gettext("GNOME Online Accounts"))
        .subtitle(gettext("Nextcloud and WebDAV accounts set up in Settings"))
        .activatable(true)
        .build();
    goa_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    {
        let window = Rc::downgrade(window);
        let fill = Rc::downgrade(&fill);
        goa_row.connect_activated(move |row| {
            if let Some(window) = window.upgrade() {
                pick_goa(row, &window, fill.clone());
            }
        });
    }
    add_group.add(&goa_row);
    for (kind, title, subtitle) in [
        (
            AccountKind::TasksOrg,
            gettext("Tasks.org"),
            gettext("With an app password"),
        ),
        (
            AccountKind::CalDav,
            gettext("CalDAV Server"),
            gettext("Any server with CalDAV task lists"),
        ),
    ] {
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(subtitle)
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let window = Rc::downgrade(window);
        let fill = fill.clone();
        row.connect_activated(move |row| {
            if let Some(window) = window.upgrade() {
                add_account(row, &window, kind, fill.clone());
            }
        });
        add_group.add(&row);
    }
    {
        let window = Rc::downgrade(window);
        let fill = fill.clone();
        add_local.connect_activated(move |row| {
            if let Some(window) = window.upgrade() {
                add_local_account(row, &window, fill.clone());
            }
        });
    }
    add_group.add(&add_local);

    let sync_group = adw::PreferencesGroup::builder()
        .title(gettext("Sync"))
        .build();
    let interval = adw::SpinRow::builder()
        .title(gettext("Sync Every"))
        .subtitle(gettext(
            "Minutes. At 0, Tasku syncs only on reminders, changes, and opening.",
        ))
        .adjustment(&gtk::Adjustment::new(60.0, 0.0, 1440.0, 15.0, 60.0, 0.0))
        .build();
    window
        .settings
        .bind("sync-interval", &interval, "value")
        .build();
    sync_group.add(&interval);

    page.add(&accounts);
    page.add(&add_group);
    page.add(&sync_group);
    page
}

fn local_row(window: &Rc<Window>, fill: std::rc::Weak<Box<dyn Fn()>>) -> adw::ActionRow {
    let count = window
        .data
        .borrow()
        .lists
        .iter()
        .filter(|list| list.account_id.is_none())
        .count() as u32;
    let row = adw::ActionRow::builder()
        .title(gettext("On This Device"))
        .subtitle(
            gettextrs::ngettext("Not synced · {} list", "Not synced · {} lists", count)
                .replace("{}", &count.to_string()),
        )
        .build();
    let remove = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(gettext("Remove Account"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let weak = Rc::downgrade(window);
    remove.connect_clicked(move |button| {
        let weak = weak.clone();
        let fill = fill.clone();
        dialogs::confirm(
            button,
            &gettext("Remove “On This Device”?"),
            &gettext(
                "Its lists and tasks are deleted. No server has a copy, so this can’t be undone.",
            ),
            &gettext("_Remove"),
            move || {
                let Some(window) = weak.upgrade() else { return };
                if let Err(err) = window.store.borrow().delete_local_lists() {
                    log::warn!("Could not remove the lists: {err}");
                    return;
                }
                let _ = window.settings.set_boolean("local-account", false);
                window.changed();
                if let Some(fill) = fill.upgrade() {
                    fill();
                }
            },
        );
    });
    row.add_suffix(&remove);
    row
}

fn add_local_account(parent: &impl IsA<gtk::Widget>, window: &Rc<Window>, fill: Fill) {
    let (dialog, done, content) = dialog_shell(&gettext("On This Device"), 360);
    let name = adw::EntryRow::builder()
        .title(gettext("First List"))
        .text(gettext("Default list"))
        .build();
    let group = adw::PreferencesGroup::builder()
        .description(gettext("Lists on this device are not synced or backed up."))
        .build();
    group.add(&name);
    content.append(&group);
    {
        let done = done.clone();
        name.connect_changed(move |entry| done.set_sensitive(!entry.text().trim().is_empty()));
    }
    let weak = Rc::downgrade(window);
    let dialog_weak = dialog.downgrade();
    done.connect_clicked(move |_| {
        let Some(window) = weak.upgrade() else { return };
        let _ = window.settings.set_boolean("local-account", true);
        if let Err(err) = window.store.borrow().add_list(name.text().trim(), "") {
            log::warn!("Could not add the list: {err}");
        }
        window.changed();
        fill();
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(parent));
}

fn pick_goa(
    parent: &impl IsA<gtk::Widget>,
    window: &Rc<Window>,
    fill: std::rc::Weak<Box<dyn Fn()>>,
) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let error = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .css_classes(["error"])
        .build();
    let group = adw::PreferencesGroup::builder()
        .description(gettext("Accounts with Calendar turned on"))
        .build();
    group.add(&list);
    let open = adw::ActionRow::builder()
        .title(gettext("Open Online Accounts"))
        .activatable(true)
        .build();
    open.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    open.connect_activated(|_| {
        glib::spawn_future_local(goa::open_settings());
    });
    let settings_group = adw::PreferencesGroup::new();
    settings_group.add(&open);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&group);
    content.append(&error);
    content.append(&settings_group);
    let toolbar = adw::ToolbarView::builder()
        .content(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .child(&content)
                .build(),
        )
        .build();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder()
        .title(gettext("GNOME Online Accounts"))
        .content_width(380)
        .child(&toolbar)
        .build();

    let weak = Rc::downgrade(window);
    let dialog_weak = dialog.downgrade();
    let parent = parent.clone().upcast::<gtk::Widget>();
    glib::spawn_future_local(async move {
        let found = goa::accounts().await;
        let Some(window) = weak.upgrade() else { return };
        let found = match found {
            Ok(found) => found,
            Err(err) => {
                log::info!("Online Accounts is not available: {err}");
                Vec::new()
            }
        };
        let added: Vec<String> = window
            .accounts
            .borrow()
            .iter()
            .filter(|a| a.kind == AccountKind::Goa)
            .map(|a| a.goa_id.clone())
            .collect();
        let available: Vec<goa::GoaAccount> = found
            .into_iter()
            .filter(|a| !added.contains(&a.id))
            .collect();
        if available.is_empty() {
            list.append(
                &adw::ActionRow::builder()
                    .title(gettext("No accounts to add"))
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        for goa_account in available {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(goa_account.display_name()).as_str())
                .subtitle(glib::markup_escape_text(&goa_account.provider_name).as_str())
                .build();
            let add = gtk::Button::builder()
                .label(gettext("_Add"))
                .use_underline(true)
                .valign(gtk::Align::Center)
                .build();
            let weak = Rc::downgrade(&window);
            let fill = fill.clone();
            let error = error.clone();
            let dialog_weak = dialog_weak.clone();
            add.connect_clicked(move |button| {
                button.set_sensitive(false);
                error.set_visible(false);
                let Some(window) = weak.upgrade() else { return };
                let button = button.clone();
                let error = error.clone();
                let dialog_weak = dialog_weak.clone();
                let name = goa_account.display_name().to_owned();
                add_goa(
                    &window,
                    goa_account.clone(),
                    fill.clone(),
                    Box::new(move |result| match result {
                        Ok(()) => {
                            if let Some(dialog) = dialog_weak.upgrade() {
                                dialog.close();
                            }
                        }
                        Err(err) => {
                            button.set_sensitive(true);
                            error.set_label(
                                &gettext("Could not add “{name}”: {error}")
                                    .replace("{name}", &name)
                                    .replace("{error}", &err),
                            );
                            error.set_visible(true);
                            if let Some(dialog) = dialog_weak.upgrade() {
                                refit(&dialog);
                            }
                        }
                    }),
                );
            });
            row.add_suffix(&add);
            list.append(&row);
        }
        // A dialog keeps the height it opened at, so it opens once the rows exist.
        dialog.present(Some(&parent));
    });
}

fn refit(dialog: &adw::Dialog) {
    let Some(child) = dialog.child() else { return };
    let width = child.width();
    if width > 0 {
        let (_, height, _, _) = child.measure(gtk::Orientation::Vertical, width);
        dialog.set_content_height(height);
    }
}

/// Shows a sign-in error where the user sees it.
fn show_error(error: &gtk::Label, text: &str) {
    error.set_label(text);
    error.set_visible(true);
    if let Some(dialog) = error
        .ancestor(adw::Dialog::static_type())
        .and_downcast::<adw::Dialog>()
    {
        refit(&dialog);
    }
}

fn sign_in_error(err: &caldav::Error, url: &str) -> String {
    match err {
        caldav::Error::Http(404, _) => {
            gettext("Nothing was found at {url}. Check the server address.").replace("{url}", url)
        }
        caldav::Error::Untrusted => gettext("The server’s certificate isn’t trusted."),
        other => other.to_string(),
    }
}

fn add_goa(
    window: &Rc<Window>,
    goa_account: goa::GoaAccount,
    fill: std::rc::Weak<Box<dyn Fn()>>,
    done: Box<dyn Fn(Result<(), String>)>,
) {
    let weak = Rc::downgrade(window);
    glib::spawn_future_local(async move {
        let result = match goa::credentials(&goa_account.id).await {
            Ok(c) => gio::spawn_blocking(move || {
                let trust = if c.accept_ssl_errors {
                    Trust::Any
                } else {
                    Trust::System
                };
                sync::verify(&c.url, &c.username, &c.password, &trust).map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|_| Err("The check stopped unexpectedly".to_owned())),
            Err(err) => Err(err),
        };
        let Some(window) = weak.upgrade() else { return };
        match result {
            Ok(home) => {
                let account = Account {
                    id: 0,
                    kind: AccountKind::Goa,
                    name: goa_account.display_name().to_owned(),
                    url: String::new(),
                    username: String::new(),
                    goa_id: goa_account.id.clone(),
                    home_url: home,
                    last_sync: None,
                    last_error: String::new(),
                    certificate: None,
                };
                if let Err(err) = window.store.borrow().add_account(&account) {
                    log::warn!("Could not add the account: {err}");
                }
                window.changed();
                service_link::sync();
                if let Some(fill) = fill.upgrade() {
                    fill();
                }
                done(Ok(()));
            }
            Err(err) => done(Err(err)),
        }
    });
}

fn add_account(parent: &impl IsA<gtk::Widget>, window: &Rc<Window>, kind: AccountKind, fill: Fill) {
    let title = match kind {
        AccountKind::TasksOrg => gettext("Tasks.org Account"),
        _ => gettext("CalDAV Account"),
    };
    let (dialog, done, content) = dialog_shell(&title, 380);
    done.set_label(&gettext("_Sign In"));
    let group = adw::PreferencesGroup::new();
    let server = adw::EntryRow::builder()
        .title(gettext("Server Address"))
        .input_purpose(gtk::InputPurpose::Url)
        .build();
    let user = adw::EntryRow::builder().title(gettext("User Name")).build();
    let password = adw::PasswordEntryRow::builder()
        .title(if kind == AccountKind::TasksOrg {
            gettext("App Password")
        } else {
            gettext("Password")
        })
        .build();
    if kind != AccountKind::TasksOrg {
        group.add(&server);
    } else {
        group.set_description(Some(&gettext(
            "Make an app password in your Tasks.org account settings, then enter the user name and password it gives you.",
        )));
    }
    group.add(&user);
    group.add(&password);
    let error = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .css_classes(["error"])
        .visible(false)
        .build();
    content.append(&group);
    content.append(&error);

    let weak = Rc::downgrade(window);
    let dialog_weak = dialog.downgrade();
    done.connect_clicked(move |done| {
        let url = if kind == AccountKind::TasksOrg {
            TASKS_ORG_URL.to_owned()
        } else {
            let text = server.text().trim().to_owned();
            if text.contains("://") {
                text
            } else {
                format!("https://{text}")
            }
        };
        let username = user.text().trim().to_owned();
        let secret = password.text().to_string();
        if username.is_empty() || secret.is_empty() || url.ends_with("://") {
            show_error(&error, &gettext("Fill in every field"));
            return;
        }
        done.set_sensitive(false);
        error.set_visible(false);
        error.set_label("");
        let weak = weak.clone();
        let dialog_weak = dialog_weak.clone();
        let error = error.clone();
        let done = done.clone();
        let fill = fill.clone();
        glib::spawn_future_local(async move {
            let mut trust = Trust::System;
            let home = loop {
                let (check_url, check_user, check_secret, check_trust) =
                    (url.clone(), username.clone(), secret.clone(), trust.clone());
                let result = gio::spawn_blocking(move || {
                    sync::verify(&check_url, &check_user, &check_secret, &check_trust)
                })
                .await
                .unwrap_or_else(|_| {
                    Err(caldav::Error::Network(
                        "The check stopped unexpectedly".to_owned(),
                    ))
                });
                match result {
                    Ok(home) => break home,
                    Err(caldav::Error::Untrusted)
                        if trust == Trust::System && kind != AccountKind::TasksOrg =>
                    {
                        if let Some(certificate) =
                            review_certificate(done.upcast_ref(), &url, None).await
                        {
                            trust = Trust::Certificate(certificate);
                            continue;
                        }
                        show_error(&error, &sign_in_error(&caldav::Error::Untrusted, &url));
                        done.set_sensitive(true);
                        return;
                    }
                    Err(err) => {
                        show_error(&error, &sign_in_error(&err, &url));
                        done.set_sensitive(true);
                        return;
                    }
                }
            };
            let Some(window) = weak.upgrade() else { return };
            let host = host_of(&url);
            let name = match kind {
                AccountKind::TasksOrg => gettext("Tasks.org"),
                _ => format!("{username}@{host}"),
            };
            let account = Account {
                id: 0,
                kind,
                name: name.clone(),
                url,
                username,
                goa_id: String::new(),
                home_url: home,
                last_sync: None,
                last_error: String::new(),
                certificate: match trust {
                    Trust::Certificate(certificate) => Some(certificate),
                    _ => None,
                },
            };
            let id = match window.store.borrow().add_account(&account) {
                Ok(id) => id,
                Err(err) => {
                    show_error(&error, &err.to_string());
                    done.set_sensitive(true);
                    return;
                }
            };
            if let Err(err) = secrets::store(id, &name, &secret).await {
                let _ = window.store.borrow().delete_account(id);
                show_error(
                    &error,
                    &gettext("The password could not be saved: {}").replace("{}", &err),
                );
                done.set_sensitive(true);
                return;
            }
            window.changed();
            service_link::sync();
            fill();
            if let Some(dialog) = dialog_weak.upgrade() {
                dialog.close();
            }
        });
    });
    dialog.present(Some(parent));
}
