use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use super::move_buttons;
use super::window::Window;

/// Parts of the task editor, by settings key. Rows share cards with their neighbors.
pub const ITEMS: [(&str, bool); 15] = [
    ("due", true),
    ("start", true),
    ("priority", true),
    ("repeat", true),
    ("list", true),
    ("tags", true),
    ("discreet", true),
    ("reminders", false),
    ("location", true),
    ("notes", false),
    ("subtasks", false),
    ("time", false),
    ("comments", false),
    ("attachments", false),
    ("info", false),
];

fn label(key: &str) -> String {
    match key {
        "due" => gettext("Due Date"),
        "start" => gettext("Start Date"),
        "priority" => gettext("Priority"),
        "repeat" => gettext("Repeat"),
        "list" => gettext("List"),
        "tags" => gettext("Tags"),
        "discreet" => gettext("Discreet Title"),
        "reminders" => gettext("Reminders"),
        "location" => gettext("Location"),
        "notes" => gettext("Notes"),
        "subtasks" => gettext("Subtasks"),
        "time" => gettext("Time"),
        "comments" => gettext("Comments"),
        "attachments" => gettext("Attachments"),
        _ => gettext("Created and Modified"),
    }
}

fn is_row(key: &str) -> bool {
    ITEMS.iter().any(|(item, row)| *item == key && *row)
}

/// The saved order, with parts missing from it appended in their default place.
pub fn order(settings: &gio::Settings) -> Vec<String> {
    let mut order: Vec<String> = settings
        .strv("editor-order")
        .iter()
        .map(|key| key.to_string())
        .filter(|key| ITEMS.iter().any(|(item, _)| item == key))
        .collect();
    for (index, (key, _)) in ITEMS.iter().enumerate() {
        if !order.iter().any(|existing| existing == key) {
            let at = ITEMS[..index]
                .iter()
                .filter_map(|(before, _)| order.iter().position(|k| k == before))
                .max()
                .map_or(0, |position| position + 1);
            order.insert(at, (*key).to_owned());
        }
    }
    order
}

pub fn hidden(settings: &gio::Settings) -> Vec<String> {
    settings
        .strv("editor-hidden")
        .iter()
        .map(|key| key.to_string())
        .collect()
}

pub struct Layout {
    sections: gtk::Box,
    widgets: HashMap<&'static str, gtk::Widget>,
    cards: RefCell<Vec<gtk::ListBox>>,
    watch: RefCell<Option<(gio::Settings, glib::SignalHandlerId)>>,
}

impl Layout {
    pub fn new(sections: gtk::Box, widgets: HashMap<&'static str, gtk::Widget>) -> Self {
        Self {
            sections,
            widgets,
            cards: RefCell::default(),
            watch: RefCell::default(),
        }
    }

    fn detach(widget: &gtk::Widget) {
        let Some(parent) = widget.parent() else {
            return;
        };
        if let Some(list) = parent.downcast_ref::<gtk::ListBox>() {
            list.remove(widget);
        } else if let Some(container) = parent.downcast_ref::<gtk::Box>() {
            container.remove(widget);
        }
    }

    pub fn arrange(&self, settings: &gio::Settings) {
        let hidden = hidden(settings);
        for widget in self.widgets.values() {
            Self::detach(widget);
        }
        for card in self.cards.take() {
            self.sections.remove(&card);
        }
        let mut cards = Vec::new();
        let mut card: Option<gtk::ListBox> = None;
        for key in order(settings) {
            if hidden.contains(&key) {
                continue;
            }
            let Some(widget) = self.widgets.get(key.as_str()) else {
                continue;
            };
            if is_row(&key) {
                let list = card.get_or_insert_with(|| {
                    let list = gtk::ListBox::builder()
                        .selection_mode(gtk::SelectionMode::None)
                        .css_classes(["boxed-list"])
                        .build();
                    self.sections.append(&list);
                    cards.push(list.clone());
                    list
                });
                list.append(widget);
            } else {
                card = None;
                self.sections.append(widget);
            }
        }
        self.cards.replace(cards);
    }
}

/// The reorder list and its Reset button, as in Android's "Edit screen options".
fn customizer(settings: &gio::Settings) -> (adw::PreferencesPage, gtk::Button) {
    let order = Rc::new(RefCell::new(order(settings)));
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let fill = {
        let settings = settings.clone();
        let order = order.clone();
        let list = list.clone();
        move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let hidden = hidden(&settings);
            for key in order.borrow().iter() {
                list.append(&item_row(
                    &settings,
                    &order,
                    &list,
                    key,
                    !hidden.contains(key),
                ));
            }
            move_buttons::update_ends(&list);
        }
    };
    fill();
    let reset = gtk::Button::builder()
        .label(gettext("_Reset"))
        .use_underline(true)
        .build();
    {
        let settings = settings.clone();
        reset.connect_clicked(move |_| {
            settings.reset("editor-order");
            settings.reset("editor-hidden");
            order.replace(self::order(&settings));
            fill();
        });
    }
    let group = adw::PreferencesGroup::builder()
        .description(gettext(
            "Drag the handles or use the arrows to reorder. Switched-off parts are not shown.",
        ))
        .build();
    group.add(&list);
    let page = adw::PreferencesPage::new();
    page.add(&group);
    (page, reset)
}

fn titled(content: &adw::PreferencesPage, reset: &gtk::Button) -> adw::ToolbarView {
    let header = adw::HeaderBar::new();
    header.pack_end(reset);
    let toolbar = adw::ToolbarView::builder().content(content).build();
    toolbar.add_top_bar(&header);
    toolbar
}

pub fn customize(window: &Rc<Window>) {
    let (content, reset) = customizer(&window.settings);
    adw::Dialog::builder()
        .title(gettext("Editor Layout"))
        .content_width(420)
        .content_height(640)
        .child(&titled(&content, &reset))
        .build()
        .present(Some(&window.window));
}

pub fn page(settings: &gio::Settings) -> adw::NavigationPage {
    let (content, reset) = customizer(settings);
    adw::NavigationPage::builder()
        .title(gettext("Editor Layout"))
        .child(&titled(&content, &reset))
        .build()
}

fn item_row(
    settings: &gio::Settings,
    order: &Rc<RefCell<Vec<String>>>,
    list: &gtk::ListBox,
    key: &str,
    shown: bool,
) -> adw::ActionRow {
    let switch = gtk::Switch::builder()
        .active(shown)
        .valign(gtk::Align::Center)
        .build();
    let row = adw::ActionRow::builder()
        .title(label(key))
        .activatable_widget(&switch)
        .build();
    row.set_widget_name(key);
    let handle = gtk::Image::builder()
        .icon_name("list-drag-handle-symbolic")
        .tooltip_text(gettext("Drag to Reorder"))
        .css_classes(["drag-handle"])
        .build();
    row.add_prefix(&handle);
    {
        let settings = settings.clone();
        let order = order.clone();
        let list = list.downgrade();
        let key = key.to_owned();
        row.add_suffix(&move_buttons::buttons(move |by| {
            let Some(list) = list.upgrade() else { return };
            let keys = {
                let mut keys = order.borrow_mut();
                if !move_buttons::shift(&mut keys, &key, by) {
                    return;
                }
                keys.clone()
            };
            apply(&settings, &list, &keys);
        }));
    }
    row.add_suffix(&switch);
    {
        let settings = settings.clone();
        let key = key.to_owned();
        switch.connect_active_notify(move |switch| {
            let mut hidden = hidden(&settings);
            hidden.retain(|existing| *existing != key);
            if !switch.is_active() {
                hidden.push(key.clone());
            }
            let refs: Vec<&str> = hidden.iter().map(String::as_str).collect();
            let _ = settings.set_strv("editor-hidden", refs);
        });
    }

    let source = gtk::DragSource::new();
    source.set_actions(gtk::gdk::DragAction::MOVE);
    let dragged_key = key.to_owned();
    let weak = row.downgrade();
    source.connect_prepare(move |source, _, _| {
        let row = weak.upgrade()?;
        source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), 0, 0);
        Some(gtk::gdk::ContentProvider::for_value(
            &format!("editor:{dragged_key}").to_value(),
        ))
    });
    handle.add_controller(source);

    let target = gtk::DropTarget::new(String::static_type(), gtk::gdk::DragAction::MOVE);
    let weak = row.downgrade();
    let settings = settings.clone();
    let order = order.clone();
    let list = list.downgrade();
    let key = key.to_owned();
    target.connect_drop(move |_, value, _, y| {
        let (Some(row), Some(list), Ok(value)) =
            (weak.upgrade(), list.upgrade(), value.get::<String>())
        else {
            return false;
        };
        let Some(dragged) = value.strip_prefix("editor:").map(str::to_owned) else {
            return false;
        };
        if dragged == key {
            return false;
        }
        let after = y > f64::from(row.height()) / 2.0;
        let mut keys = order.borrow_mut();
        keys.retain(|existing| *existing != dragged);
        let Some(at) = keys.iter().position(|existing| *existing == key) else {
            return false;
        };
        keys.insert(if after { at + 1 } else { at }, dragged);
        apply(&settings, &list, &keys);
        true
    });
    row.add_controller(target);
    row
}

fn apply(settings: &gio::Settings, list: &gtk::ListBox, keys: &[String]) {
    let mut rows = Vec::new();
    while let Some(child) = list.first_child() {
        list.remove(&child);
        rows.push(child);
    }
    for key in keys {
        if let Some(row) = rows.iter().find(|row| row.widget_name() == key.as_str()) {
            list.append(row);
        }
    }
    move_buttons::update_ends(list);
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let _ = settings.set_strv("editor-order", refs);
}

/// Rearranges `layout` whenever the editor settings change, until it is dropped.
pub fn watch(settings: &gio::Settings, layout: &Rc<Layout>) {
    let weak = Rc::downgrade(layout);
    let handler = settings.connect_changed(None, move |settings, key| {
        if matches!(key, "editor-order" | "editor-hidden")
            && let Some(layout) = weak.upgrade()
        {
            layout.arrange(settings);
        }
    });
    layout.watch.replace(Some((settings.clone(), handler)));
}

impl Drop for Layout {
    fn drop(&mut self) {
        if let Some((settings, handler)) = self.watch.take() {
            settings.disconnect(handler);
        }
    }
}
