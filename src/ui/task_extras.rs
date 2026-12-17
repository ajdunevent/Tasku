use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use chrono::Utc;
use gettextrs::gettext;
use gtk::gio;

use tasku::model::{Attachment, Comment, Timer, When, format_duration};
use tasku::{actions, dates, files};

use super::dialogs::{self, dialog_shell};
use super::window::Window;

/// Files past this size are attached only after a warning.
const LARGE_FILE: i64 = 25 * 1024 * 1024;

pub struct Extras {
    window: Weak<Window>,
    task: std::cell::Cell<i64>,
    time_group: adw::PreferencesGroup,
    comments_group: adw::PreferencesGroup,
    attachments_group: adw::PreferencesGroup,
    rows: RefCell<Vec<(adw::PreferencesGroup, gtk::Widget)>>,
    ticker: RefCell<Option<glib::SourceId>>,
}

impl Drop for Extras {
    fn drop(&mut self) {
        if let Some(source) = self.ticker.take() {
            source.remove();
        }
    }
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build()
}

fn open_file(window: &Window, file: &str) {
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(files::path_of(file))));
    launcher.launch(Some(&window.window), gio::Cancellable::NONE, |result| {
        if let Err(err) = result {
            log::warn!("Could not open the file: {err}");
        }
    });
}

impl Extras {
    pub fn new(window: &Rc<Window>, builder: &gtk::Builder, task: i64) -> Rc<Self> {
        let this = Rc::new(Self {
            window: Rc::downgrade(window),
            task: std::cell::Cell::new(task),
            time_group: super::object(builder, "time_group"),
            comments_group: super::object(builder, "comments_group"),
            attachments_group: super::object(builder, "attachments_group"),
            rows: RefCell::default(),
            ticker: RefCell::default(),
        });
        let add: gtk::Button = super::object(builder, "add_attachment");
        let weak = Rc::downgrade(&this);
        add.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.attach();
            }
        });
        this
    }

    fn add(&self, group: &adw::PreferencesGroup, row: &impl IsA<gtk::Widget>) {
        group.add(row);
        self.rows
            .borrow_mut()
            .push((group.clone(), row.clone().upcast()));
    }

    fn changed(&self) {
        if let Some(window) = self.window.upgrade() {
            window.changed();
        }
    }

    pub fn load(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        for (group, row) in self.rows.take() {
            group.remove(&row);
        }
        if let Some(source) = self.ticker.take() {
            source.remove();
        }
        let id = self.task.get();
        let (timer, comments, attachments) = {
            let store = window.store.borrow();
            (
                store.timer(id).unwrap_or_default(),
                store.comments_of(id).unwrap_or_default(),
                store.attachments_of(id).unwrap_or_default(),
            )
        };
        self.load_time(&timer);
        for comment in &comments {
            let row = self.comment_row(comment);
            self.add(&self.comments_group, &row);
        }
        let entry = self.comment_entry();
        self.add(&self.comments_group, &entry);
        for attachment in &attachments {
            let row = self.attachment_row(attachment);
            self.add(&self.attachments_group, &row);
        }
        if attachments.is_empty() {
            let row = adw::ActionRow::builder()
                .title(gettext("No attachments"))
                .css_classes(["dim-label"])
                .build();
            self.add(&self.attachments_group, &row);
        }
    }

    fn load_time(self: &Rc<Self>, timer: &Timer) {
        let id = self.task.get();
        let estimate = adw::ActionRow::builder()
            .title(gettext("Estimate"))
            .subtitle(if timer.estimated_seconds > 0 {
                format_duration(timer.estimated_seconds)
            } else {
                gettext("None")
            })
            .activatable(true)
            .build();
        let weak = Rc::downgrade(self);
        let estimated = timer.estimated_seconds;
        estimate.connect_activated(move |row| {
            let weak = weak.clone();
            pick_duration(row, &gettext("Estimate"), estimated, move |seconds| {
                let Some(this) = weak.upgrade() else { return };
                this.edit_timer(|timer| timer.estimated_seconds = seconds);
            });
        });
        self.add(&self.time_group, &estimate);

        let spent = adw::ActionRow::builder()
            .title(gettext("Time Spent"))
            .activatable(!timer.is_running())
            .build();
        let update = {
            let spent = spent.clone();
            let timer = *timer;
            move || {
                let text = format_duration(timer.spent(Utc::now()));
                spent.set_subtitle(&match timer.started {
                    Some(started) => gettext("{spent} · running since {time}")
                        .replace("{spent}", &text)
                        .replace(
                            "{time}",
                            &dates::format_when(When::Time(started), Utc::now()),
                        ),
                    None => text,
                });
            }
        };
        update();
        if timer.is_running() {
            let source = glib::timeout_add_seconds_local(30, move || {
                update();
                glib::ControlFlow::Continue
            });
            self.ticker.replace(Some(source));
        }
        let toggle = if timer.is_running() {
            icon_button("media-playback-stop-symbolic", &gettext("Stop Timer"))
        } else {
            icon_button("media-playback-start-symbolic", &gettext("Start Timer"))
        };
        let running = timer.is_running();
        let weak = self.window.clone();
        let this = Rc::downgrade(self);
        toggle.connect_clicked(move |_| {
            let (Some(window), Some(this)) = (weak.upgrade(), this.upgrade()) else {
                return;
            };
            let result = if running {
                actions::stop_timer(&mut window.store.borrow_mut(), id, Utc::now())
            } else {
                actions::start_timer(&window.store.borrow(), id, Utc::now())
            };
            if let Err(err) = result {
                log::warn!("Could not change the timer: {err}");
            }
            this.changed();
            this.load();
        });
        spent.add_suffix(&toggle);
        let weak = Rc::downgrade(self);
        let elapsed = timer.elapsed_seconds;
        spent.connect_activated(move |row| {
            let weak = weak.clone();
            pick_duration(row, &gettext("Time Spent"), elapsed, move |seconds| {
                let Some(this) = weak.upgrade() else { return };
                this.edit_timer(|timer| timer.elapsed_seconds = seconds);
            });
        });
        self.add(&self.time_group, &spent);
    }

    fn edit_timer(self: &Rc<Self>, edit: impl FnOnce(&mut Timer)) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        {
            let store = window.store.borrow();
            let mut timer = store.timer(self.task.get()).unwrap_or_default();
            edit(&mut timer);
            if let Err(err) = store.set_timer(&timer) {
                log::warn!("Could not save the time: {err}");
            }
        }
        self.changed();
        self.load();
    }

    fn comment_row(self: &Rc<Self>, comment: &Comment) -> adw::ActionRow {
        let now = Utc::now();
        let title = if comment.message.is_empty() {
            gettext("Photo")
        } else {
            comment.message.clone()
        };
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&title))
            .subtitle(dates::format_when(When::Time(comment.created), now))
            .title_lines(0)
            .build();
        if let Some(picture) = &comment.picture {
            let thumbnail = gtk::Picture::builder()
                .file(&gio::File::for_path(files::path_of(picture)))
                .content_fit(gtk::ContentFit::Cover)
                .width_request(48)
                .height_request(48)
                .valign(gtk::Align::Center)
                .css_classes(["comment-picture"])
                .build();
            row.add_prefix(&thumbnail);
            row.set_activatable(true);
            let weak = self.window.clone();
            let picture = picture.clone();
            row.connect_activated(move |_| {
                if let Some(window) = weak.upgrade() {
                    open_file(&window, &picture);
                }
            });
        }
        let remove = icon_button("edit-delete-symbolic", &gettext("Delete Comment"));
        let weak = Rc::downgrade(self);
        let comment = comment.clone();
        remove.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let Some(window) = this.window.upgrade() else {
                return;
            };
            if let Err(err) = window.store.borrow().delete_comment(comment.id) {
                log::warn!("Could not delete the comment: {err}");
            }
            if let Some(picture) = &comment.picture {
                files::remove(picture);
            }
            this.load();
        });
        row.add_suffix(&remove);
        row
    }

    fn comment_entry(self: &Rc<Self>) -> adw::EntryRow {
        let entry = adw::EntryRow::builder()
            .title(gettext("Add a comment"))
            .show_apply_button(true)
            .build();
        let photo = icon_button("camera-photo-symbolic", &gettext("Add a Photo"));
        entry.add_suffix(&photo);
        let weak = Rc::downgrade(self);
        entry.connect_apply(move |entry| {
            let Some(this) = weak.upgrade() else { return };
            let message = entry.text().trim().to_owned();
            if !message.is_empty() {
                this.add_comment(message, None);
            }
        });
        let weak = Rc::downgrade(self);
        let entry_weak = entry.downgrade();
        photo.connect_clicked(move |_| {
            let (Some(this), Some(entry)) = (weak.upgrade(), entry_weak.upgrade()) else {
                return;
            };
            let Some(window) = this.window.upgrade() else {
                return;
            };
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(&gettext("Images")));
            filter.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dialog = gtk::FileDialog::builder()
                .title(gettext("Add a Photo"))
                .filters(&filters)
                .default_filter(&filter)
                .build();
            let weak = Rc::downgrade(&this);
            dialog.open(
                Some(&window.window),
                gio::Cancellable::NONE,
                move |result| {
                    let (Some(this), Ok(file)) = (weak.upgrade(), result) else {
                        return;
                    };
                    let Some(path) = file.path() else { return };
                    match files::copy_in(&path) {
                        Ok((name, _)) => {
                            let message = entry.text().trim().to_owned();
                            this.add_comment(message, Some(name));
                        }
                        Err(err) => log::warn!("Could not copy the photo: {err}"),
                    }
                },
            );
        });
        entry
    }

    fn add_comment(self: &Rc<Self>, message: String, picture: Option<String>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let comment = Comment {
            id: 0,
            task_id: self.task.get(),
            message,
            picture,
            created: Utc::now(),
        };
        if let Err(err) = window.store.borrow().add_comment(&comment) {
            log::warn!("Could not add the comment: {err}");
        }
        self.load();
    }

    fn attachment_row(self: &Rc<Self>, attachment: &Attachment) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&attachment.name))
            .subtitle(glib::format_size(attachment.size.max(0) as u64))
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name("mail-attachment-symbolic"));
        let weak = self.window.clone();
        let file = attachment.file.clone();
        row.connect_activated(move |_| {
            if let Some(window) = weak.upgrade() {
                open_file(&window, &file);
            }
        });
        let remove = icon_button("edit-delete-symbolic", &gettext("Remove Attachment"));
        let weak = Rc::downgrade(self);
        let attachment = attachment.clone();
        remove.connect_clicked(move |button| {
            let weak = weak.clone();
            let attachment = attachment.clone();
            dialogs::confirm(
                button,
                &gettext("Remove “{}”?").replace("{}", &attachment.name),
                &gettext("Tasku's copy of the file is deleted"),
                &gettext("_Remove"),
                move || {
                    let Some(this) = weak.upgrade() else { return };
                    let Some(window) = this.window.upgrade() else {
                        return;
                    };
                    if let Err(err) = window.store.borrow().delete_attachment(attachment.id) {
                        log::warn!("Could not remove the attachment: {err}");
                    }
                    files::remove(&attachment.file);
                    this.load();
                },
            );
        });
        row.add_suffix(&remove);
        row
    }

    fn attach(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Attach Files"))
            .build();
        let weak = Rc::downgrade(self);
        dialog.open_multiple(
            Some(&window.window),
            gio::Cancellable::NONE,
            move |result| {
                let (Some(this), Ok(chosen)) = (weak.upgrade(), result) else {
                    return;
                };
                let paths: Vec<PathBuf> = (0..chosen.n_items())
                    .filter_map(|index| chosen.item(index).and_downcast::<gio::File>())
                    .filter_map(|file| file.path())
                    .collect();
                let large: i64 = paths
                    .iter()
                    .filter_map(|path| std::fs::metadata(path).ok())
                    .map(|meta| i64::try_from(meta.len()).unwrap_or(i64::MAX))
                    .filter(|size| *size > LARGE_FILE)
                    .sum();
                if large > 0 {
                    let Some(window) = this.window.upgrade() else {
                        return;
                    };
                    let weak = Rc::downgrade(&this);
                    dialogs::confirm(
                        &window.window,
                        &gettext("Attach Large Files?"),
                        &gettext("Tasku keeps its own copy, which takes {} on this device")
                            .replace("{}", &glib::format_size(large as u64)),
                        &gettext("_Attach"),
                        move || {
                            if let Some(this) = weak.upgrade() {
                                this.copy_files(&paths);
                            }
                        },
                    );
                } else {
                    this.copy_files(&paths);
                }
            },
        );
    }

    fn copy_files(self: &Rc<Self>, paths: &[PathBuf]) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        for path in paths {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            match files::copy_in(path) {
                Ok((file, size)) => {
                    let attachment = Attachment {
                        id: 0,
                        task_id: self.task.get(),
                        name,
                        file,
                        size,
                        created: Utc::now(),
                    };
                    if let Err(err) = window.store.borrow().add_attachment(&attachment) {
                        log::warn!("Could not attach {}: {err}", attachment.name);
                        files::remove(&attachment.file);
                    }
                }
                Err(err) => log::warn!("Could not copy {name}: {err}"),
            }
        }
        self.load();
    }
}

fn pick_duration(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    seconds: i64,
    done: impl Fn(i64) + 'static,
) {
    let (dialog, done_button, content) = dialog_shell(title, 320);
    let minutes = (seconds.max(0) + 59) / 60;
    let hours = adw::SpinRow::with_range(0.0, 999.0, 1.0);
    hours.set_title(&gettext("Hours"));
    hours.set_value((minutes / 60) as f64);
    let mins = adw::SpinRow::with_range(0.0, 59.0, 5.0);
    mins.set_title(&gettext("Minutes"));
    mins.set_value((minutes % 60) as f64);
    let group = adw::PreferencesGroup::new();
    group.add(&hours);
    group.add(&mins);
    content.append(&group);
    let weak = dialog.downgrade();
    done_button.connect_clicked(move |_| {
        done((hours.value() as i64 * 60 + mins.value() as i64) * 60);
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(parent));
}
