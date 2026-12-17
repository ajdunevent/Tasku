use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use chrono::Utc;
use gettextrs::{gettext, ngettext};
use gtk::subclass::prelude::*;

use tasku::dates;
use tasku::query::{GroupKey, Item, View};

use super::window::Window;
use super::{priority_class, priority_name, symbols};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TaskRow {
        pub task_box: RefCell<Option<gtk::Box>>,
        pub indent: RefCell<Option<gtk::Box>>,
        pub expander: RefCell<Option<gtk::Button>>,
        pub handle: RefCell<Option<gtk::Image>>,
        pub check: RefCell<Option<gtk::CheckButton>>,
        pub title: RefCell<Option<gtk::Label>>,
        pub due: RefCell<Option<gtk::Label>>,
        pub notes: RefCell<Option<gtk::Label>>,
        pub chips: RefCell<Option<adw::WrapBox>>,
        pub header: RefCell<Option<gtk::Label>>,
        pub completed: RefCell<Option<gtk::Button>>,
        pub task_id: Cell<Option<i64>>,
        pub binding: Cell<bool>,
        pub window: RefCell<Weak<Window>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TaskRow {
        const NAME: &'static str = "TaskuTaskRow";
        type Type = super::TaskRow;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for TaskRow {}
    impl WidgetImpl for TaskRow {}
    impl BoxImpl for TaskRow {}
}

glib::wrapper! {
    pub struct TaskRow(ObjectSubclass<imp::TaskRow>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

/// Short previews join the lines, because a label limits lines per paragraph.
fn notes_preview(notes: &str, full: bool) -> String {
    let text = if tasku::markdown::enabled() {
        tasku::markdown::plain(notes)
    } else {
        notes.to_owned()
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(if full { "\n" } else { " " })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChipLook {
    IconAndName,
    Name,
    Icon,
}

impl ChipLook {
    fn from_settings(settings: &gio::Settings) -> Self {
        match settings.string("chip-appearance").as_str() {
            "text" => Self::Name,
            "icon" => Self::Icon,
            _ => Self::IconAndName,
        }
    }
}

/// `color` pulled toward black, or white in dark style, so light colors stay readable.
fn readable(color: &str, dark: bool) -> Option<String> {
    let color = gtk::gdk::RGBA::parse(color).ok()?;
    let toward = if dark { 1.0 } else { 0.0 };
    let mix = |a: f32| ((a * 0.65 + toward * 0.35) * 255.0).round() as u8;
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        mix(color.red()),
        mix(color.green()),
        mix(color.blue())
    ))
}

fn item_chip(
    look: ChipLook,
    (icon, fallback, color): (&str, &str, &str),
    name: &str,
    dark: bool,
) -> gtk::Box {
    let chip = gtk::Box::builder().spacing(4).css_classes(["chip"]).build();
    if look != ChipLook::Name {
        chip.append(&super::symbols::icon_or(icon, fallback, color));
    }
    if look == ChipLook::Icon {
        chip.set_tooltip_text(Some(name));
        chip.update_property(&[gtk::accessible::Property::Label(name)]);
    } else {
        let label = gtk::Label::new(None);
        match readable(color, dark).filter(|_| look == ChipLook::Name) {
            Some(tint) => label.set_markup(&format!(
                "<span foreground=\"{tint}\">{}</span>",
                glib::markup_escape_text(name)
            )),
            None => label.set_text(name),
        }
        chip.append(&label);
    }
    chip
}

fn chip(icon: Option<&str>, text: &str) -> gtk::Box {
    let chip = gtk::Box::builder().spacing(4).css_classes(["chip"]).build();
    if let Some(icon) = icon {
        chip.append(&gtk::Image::builder().icon_name(icon).pixel_size(12).build());
    }
    if !text.is_empty() {
        chip.append(&gtk::Label::new(Some(text)));
    }
    chip
}

impl TaskRow {
    pub fn new(window: Weak<Window>) -> Self {
        let row: Self = glib::Object::builder()
            .property("orientation", gtk::Orientation::Vertical)
            .build();
        let imp = row.imp();
        imp.window.replace(window);

        let header = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["group-header"])
            .build();

        let completed = gtk::Button::builder()
            .css_classes(["flat", "completed-header"])
            .halign(gtk::Align::Start)
            .build();
        {
            let weak = row.downgrade();
            completed.connect_clicked(move |_| {
                let Some(row) = weak.upgrade() else { return };
                if let Some(window) = row.imp().window.borrow().upgrade() {
                    window.toggle_completed_section();
                }
            });
        }

        let task_box = gtk::Box::builder()
            .spacing(8)
            .css_classes(["task-row"])
            .build();
        let indent = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let expander = gtk::Button::builder()
            .css_classes(["flat", "circular"])
            .valign(gtk::Align::Center)
            .build();
        let check = gtk::CheckButton::builder()
            .valign(gtk::Align::Center)
            .css_classes(["task-check"])
            .build();
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        let title = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["task-title"])
            .build();
        let due = gtk::Label::builder()
            .valign(gtk::Align::Start)
            .css_classes(["task-due"])
            .build();
        let title_line = gtk::Box::builder().spacing(8).build();
        title_line.append(&title);
        title_line.append(&due);
        let notes = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["task-notes"])
            .build();
        let chips = adw::WrapBox::builder()
            .child_spacing(10)
            .line_spacing(2)
            .build();
        text.append(&title_line);
        text.append(&notes);
        text.append(&chips);
        task_box.append(&indent);
        task_box.append(&check);
        task_box.append(&text);
        task_box.append(&expander);
        let handle = gtk::Image::builder()
            .icon_name("list-drag-handle-symbolic")
            .tooltip_text(gettext("Drag to Reorder"))
            .valign(gtk::Align::Center)
            .css_classes(["drag-handle"])
            .build();
        task_box.append(&handle);
        row.setup_drag(&handle, &task_box);
        row.setup_selection_gestures(&task_box);

        {
            let weak = row.downgrade();
            check.connect_toggled(move |check| {
                let Some(row) = weak.upgrade() else { return };
                let imp = row.imp();
                if imp.binding.get() {
                    return;
                }
                let (Some(id), Some(window)) = (imp.task_id.get(), imp.window.borrow().upgrade())
                else {
                    return;
                };
                let active = check.is_active();
                // The list rebuilds after the change, which unbinds this row.
                glib::idle_add_local_once(move || window.set_completed(id, active));
            });
        }
        {
            let weak = row.downgrade();
            expander.connect_clicked(move |_| {
                let Some(row) = weak.upgrade() else { return };
                let imp = row.imp();
                if let (Some(id), Some(window)) = (imp.task_id.get(), imp.window.borrow().upgrade())
                {
                    window.toggle_collapsed(id);
                }
            });
        }

        row.append(&header);
        row.append(&completed);
        row.append(&task_box);
        imp.header.replace(Some(header));
        imp.completed.replace(Some(completed));
        imp.task_box.replace(Some(task_box));
        imp.indent.replace(Some(indent));
        imp.expander.replace(Some(expander));
        imp.handle.replace(Some(handle));
        imp.check.replace(Some(check));
        imp.title.replace(Some(title));
        imp.due.replace(Some(due));
        imp.notes.replace(Some(notes));
        imp.chips.replace(Some(chips));
        row
    }

    fn window(&self) -> Option<Rc<Window>> {
        self.imp().window.borrow().upgrade()
    }

    fn setup_selection_gestures(&self, task_box: &gtk::Box) {
        let long_press = gtk::GestureLongPress::new();
        let weak = self.downgrade();
        long_press.connect_pressed(move |gesture, _, _| {
            let Some(row) = weak.upgrade() else { return };
            if let (Some(id), Some(window)) = (row.imp().task_id.get(), row.window()) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                window.begin_selection(id);
            }
        });
        task_box.add_controller(long_press);
        let click = gtk::GestureClick::builder()
            .button(gtk::gdk::BUTTON_SECONDARY)
            .build();
        let weak = self.downgrade();
        click.connect_pressed(move |gesture, _, _, _| {
            let Some(row) = weak.upgrade() else { return };
            if let (Some(id), Some(window)) = (row.imp().task_id.get(), row.window()) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                window.begin_selection(id);
            }
        });
        task_box.add_controller(click);
    }

    /// Dragging starts from the handle only, so the list still scrolls by touch.
    fn setup_drag(&self, handle: &gtk::Image, task_box: &gtk::Box) {
        let source = gtk::DragSource::new();
        source.set_actions(gtk::gdk::DragAction::MOVE);
        let weak = self.downgrade();
        source.connect_prepare(move |source, _, _| {
            let row = weak.upgrade()?;
            let id = row.imp().task_id.get()?;
            let paintable = gtk::WidgetPaintable::new(Some(&row));
            source.set_icon(Some(&paintable), 0, 0);
            Some(gtk::gdk::ContentProvider::for_value(&id.to_value()))
        });
        handle.add_controller(source);

        let target = gtk::DropTarget::new(i64::static_type(), gtk::gdk::DragAction::MOVE);
        let weak = self.downgrade();
        target.connect_drop(move |_, value, _, y| {
            let Some(row) = weak.upgrade() else {
                return false;
            };
            let (Ok(dragged), Some(id), Some(window)) =
                (value.get::<i64>(), row.imp().task_id.get(), row.window())
            else {
                return false;
            };
            let after = y > f64::from(row.height()) / 2.0;
            glib::idle_add_local_once(move || window.move_task(dragged, id, after));
            true
        });
        task_box.add_controller(target);
    }

    pub fn bind(&self, item: &Item, window: &Window, list_item: &gtk::ListItem) {
        let imp = self.imp();
        let header = imp.header.borrow().clone().unwrap();
        let completed = imp.completed.borrow().clone().unwrap();
        let task_box = imp.task_box.borrow().clone().unwrap();
        header.set_visible(false);
        completed.set_visible(false);
        task_box.set_visible(false);
        imp.task_id.set(None);
        list_item.set_activatable(false);
        list_item.set_selectable(false);

        match item {
            Item::Header { key, count } => {
                header.set_visible(true);
                header.set_label(&format!("{}  ·  {count}", window.group_title(key)));
                if *key == GroupKey::Overdue {
                    header.add_css_class("overdue");
                } else {
                    header.remove_css_class("overdue");
                }
            }
            Item::Completed { count, expanded } => {
                completed.set_visible(true);
                let content = adw::ButtonContent::builder()
                    .icon_name(if *expanded {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    })
                    .label(gettext("Completed  ·  {}").replace("{}", &count.to_string()))
                    .build();
                completed.set_child(Some(&content));
            }
            Item::Task { id, depth } => {
                let data = window.data.borrow();
                let Some(task) = data.tasks.get(id) else {
                    return;
                };
                list_item.set_activatable(true);
                task_box.set_visible(true);
                imp.task_id.set(Some(*id));
                let now = Utc::now();

                imp.indent
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .set_width_request(*depth as i32 * 24);

                let children = data.children_of(*id);
                let expander = imp.expander.borrow().clone().unwrap();
                expander.set_visible(!children.is_empty());
                expander.set_icon_name(if task.collapsed {
                    "pan-end-symbolic"
                } else {
                    "pan-down-symbolic"
                });
                expander.set_tooltip_text(Some(&if task.collapsed {
                    gettext("Show Subtasks")
                } else {
                    gettext("Hide Subtasks")
                }));

                let check = imp.check.borrow().clone().unwrap();
                imp.binding.set(true);
                check.set_active(task.is_completed());
                imp.binding.set(false);
                for priority in tasku::model::Priority::ALL {
                    check.remove_css_class(priority_class(priority));
                }
                check.add_css_class(priority_class(task.priority));
                check.set_tooltip_text(Some(
                    &gettext("Priority: {}").replace("{}", &priority_name(task.priority)),
                ));

                let title = imp.title.borrow().clone().unwrap();
                title.set_markup(&tasku::markdown::display_markup(&task.title));
                let full_titles = window.settings.boolean("full-titles");
                title.set_wrap(full_titles);
                title.set_ellipsize(if full_titles {
                    gtk::pango::EllipsizeMode::None
                } else {
                    gtk::pango::EllipsizeMode::End
                });

                let due_label = imp.due.borrow().clone().unwrap();
                match task.due {
                    Some(due) => {
                        due_label.set_label(&dates::format_when(due, now));
                        due_label.set_visible(true);
                    }
                    None => due_label.set_visible(false),
                }
                if task.is_overdue(now) {
                    due_label.add_css_class("overdue");
                } else {
                    due_label.remove_css_class("overdue");
                }

                let show_notes = window.settings.boolean("show-notes");
                let notes = imp.notes.borrow().clone().unwrap();
                let full_notes = window.settings.boolean("full-notes");
                let preview = notes_preview(&task.notes, full_notes);
                notes.set_visible(show_notes && !preview.is_empty());
                notes.set_markup(&tasku::markdown::text_markup(&preview));
                if full_notes {
                    notes.set_lines(-1);
                    notes.set_ellipsize(gtk::pango::EllipsizeMode::None);
                } else {
                    notes.set_lines(2);
                    notes.set_ellipsize(gtk::pango::EllipsizeMode::End);
                }

                imp.handle
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .set_visible(window.can_reorder());
                if window.is_selected(*id) {
                    task_box.add_css_class("selected-task");
                } else {
                    task_box.remove_css_class("selected-task");
                }

                if task.is_completed() {
                    task_box.add_css_class("completed");
                } else {
                    task_box.remove_css_class("completed");
                }
                if !task.is_completed() && task.is_hidden(now) {
                    task_box.add_css_class("hidden-task");
                } else {
                    task_box.remove_css_class("hidden-task");
                }

                let chips = imp.chips.borrow().clone().unwrap();
                while let Some(child) = chips.first_child() {
                    chips.remove(&child);
                }
                let shows = |key: &str| window.settings.boolean(key);
                if shows("show-start-chips")
                    && !task.is_completed()
                    && let Some(start) = task.start.filter(|_| task.is_hidden(now))
                {
                    chips.append(&chip(
                        Some("task-due-symbolic"),
                        &gettext("Starts {}").replace("{}", &dates::format_when(start, now)),
                    ));
                }
                if task.is_recurring() {
                    chips.append(&chip(Some("media-playlist-repeat-symbolic"), ""));
                }
                if shows("show-subtask-chips") && task.collapsed && !children.is_empty() {
                    let count = children.len() as u32;
                    chips.append(&chip(
                        None,
                        &ngettext("{} subtask", "{} subtasks", count)
                            .replace("{}", &count.to_string()),
                    ));
                }
                let view = window.view();
                let look = ChipLook::from_settings(&window.settings);
                let dark = adw::StyleManager::default().is_dark();
                if shows("show-list-chips")
                    && *depth == 0
                    && !matches!(view, View::List(_))
                    && let Some(list) = data.list(task.list_id)
                {
                    chips.append(&item_chip(
                        look,
                        (&list.icon, symbols::LIST, &list.color),
                        &list.name,
                        dark,
                    ));
                }
                for tag in data.tags_of(*id) {
                    if !shows("show-tag-chips") || view == View::Tag(tag.id) {
                        continue;
                    }
                    chips.append(&item_chip(
                        look,
                        (&tag.icon, symbols::LABEL, &tag.color),
                        &tag.name,
                        dark,
                    ));
                }
                if shows("show-place-chips")
                    && let Some(place) = data.task_places.get(id).and_then(|&p| data.place(p))
                    && view != View::Place(place.id)
                {
                    chips.append(&item_chip(
                        look,
                        (&place.icon, symbols::PLACE, &place.color),
                        &place.display_name(),
                        dark,
                    ));
                }
                if !show_notes && !task.notes.trim().is_empty() {
                    chips.append(&chip(Some("text-x-generic-symbolic"), ""));
                }
                if data.running.contains(id) {
                    let timer = chip(Some("tasku-timer-symbolic"), "");
                    timer.set_tooltip_text(Some(&gettext("Timer running")));
                    timer.add_css_class("accent");
                    chips.append(&timer);
                }
                chips.set_visible(chips.first_child().is_some());
            }
        }
    }

    pub fn unbind(&self) {
        self.imp().task_id.set(None);
    }
}

pub fn factory(window: &Rc<Window>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let weak = Rc::downgrade(window);
    factory.connect_setup(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        list_item.set_child(Some(&TaskRow::new(weak.clone())));
    });
    let weak = Rc::downgrade(window);
    factory.connect_bind(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(row), Some(item), Some(window)) = (
            list_item.child().and_downcast::<TaskRow>(),
            list_item.item().and_downcast::<glib::BoxedAnyObject>(),
            weak.upgrade(),
        ) else {
            return;
        };
        row.bind(&item.borrow::<Item>(), &window, list_item);
    });
    factory.connect_unbind(|_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let Some(row) = list_item.child().and_downcast::<TaskRow>() {
            row.unbind();
        }
    });
    factory
}
