use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use tasku::store::SidebarKind;

use super::window::Window;
use super::{move_buttons, symbols};

struct Entry {
    id: i64,
    name: String,
    icon: gtk::Widget,
}

struct Section {
    kind: SidebarKind,
    ids: RefCell<Vec<i64>>,
    list: gtk::ListBox,
}

/// The items of one sidebar section, in sidebar order. Lists belong to an account, or to
/// the device when `account` is None.
fn entries(window: &Window, kind: SidebarKind, account: Option<i64>) -> Vec<Entry> {
    let data = window.data.borrow();
    match kind {
        SidebarKind::List => data
            .lists
            .iter()
            .filter(|list| list.account_id == account)
            .map(|list| Entry {
                id: list.id,
                name: list.name.clone(),
                icon: symbols::icon_or(&list.icon, symbols::LIST, &list.color),
            })
            .collect(),
        SidebarKind::Filter => data
            .filters
            .iter()
            .map(|filter| Entry {
                id: filter.id,
                name: filter.name.clone(),
                icon: symbols::icon_or(&filter.icon, "filter_list", &filter.color),
            })
            .collect(),
        SidebarKind::Tag => data
            .tags
            .iter()
            .map(|tag| Entry {
                id: tag.id,
                name: tag.name.clone(),
                icon: symbols::icon_or(&tag.icon, symbols::LABEL, &tag.color),
            })
            .collect(),
        SidebarKind::Place => data
            .places
            .iter()
            .map(|place| Entry {
                id: place.id,
                name: place.display_name(),
                icon: symbols::icon_or(&place.icon, symbols::PLACE, &place.color),
            })
            .collect(),
    }
}

pub fn count(window: &Window, kind: SidebarKind, account: Option<i64>) -> usize {
    match kind {
        SidebarKind::List => window
            .data
            .borrow()
            .lists
            .iter()
            .filter(|list| list.account_id == account)
            .count(),
        SidebarKind::Filter => window.data.borrow().filters.len(),
        SidebarKind::Tag => window.data.borrow().tags.len(),
        SidebarKind::Place => window.data.borrow().places.len(),
    }
}

/// A page that reorders one section of the sidebar by dragging.
pub fn page(
    window: &Rc<Window>,
    title: &str,
    kind: SidebarKind,
    account: Option<i64>,
) -> adw::NavigationPage {
    let entries = entries(window, kind, account);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let section = Rc::new(Section {
        kind,
        ids: RefCell::new(entries.iter().map(|entry| entry.id).collect()),
        list: list.clone(),
    });
    for entry in entries {
        list.append(&row(window, &section, entry));
    }
    move_buttons::update_ends(&list);
    let group = adw::PreferencesGroup::builder()
        .description(gettext("Drag the handles or use the arrows to reorder"))
        .build();
    group.add(&list);
    let preferences = adw::PreferencesPage::new();
    preferences.add(&group);
    let toolbar = adw::ToolbarView::builder().content(&preferences).build();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    adw::NavigationPage::builder()
        .title(title)
        .child(&toolbar)
        .build()
}

fn row(window: &Rc<Window>, section: &Rc<Section>, entry: Entry) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(&entry.name).build();
    row.set_widget_name(&entry.id.to_string());
    row.add_prefix(&entry.icon);
    let handle = gtk::Image::builder()
        .icon_name("list-drag-handle-symbolic")
        .tooltip_text(gettext("Drag to Reorder"))
        .css_classes(["drag-handle"])
        .build();
    {
        let section = section.clone();
        let window = Rc::downgrade(window);
        let id = entry.id;
        row.add_suffix(&move_buttons::buttons(move |by| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let order = {
                let mut ids = section.ids.borrow_mut();
                if !move_buttons::shift(&mut ids, &id, by) {
                    return;
                }
                ids.clone()
            };
            apply(&window, &section, &order);
        }));
    }
    row.add_suffix(&handle);

    let source = gtk::DragSource::new();
    source.set_actions(gtk::gdk::DragAction::MOVE);
    let key = format!("sidebar:{}", entry.id);
    let weak = row.downgrade();
    source.connect_prepare(move |source, _, _| {
        let row = weak.upgrade()?;
        source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), 0, 0);
        Some(gtk::gdk::ContentProvider::for_value(&key.to_value()))
    });
    handle.add_controller(source);

    let target = gtk::DropTarget::new(String::static_type(), gtk::gdk::DragAction::MOVE);
    let weak_row = row.downgrade();
    let section = section.clone();
    let window = Rc::downgrade(window);
    let id = entry.id;
    target.connect_drop(move |_, value, _, y| {
        let (Some(row), Some(window), Ok(key)) =
            (weak_row.upgrade(), window.upgrade(), value.get::<String>())
        else {
            return false;
        };
        let Some(dragged) = key
            .strip_prefix("sidebar:")
            .and_then(|id| id.parse::<i64>().ok())
        else {
            return false;
        };
        if dragged == id {
            return false;
        }
        let after = y > f64::from(row.height()) / 2.0;
        let mut ids = section.ids.borrow_mut();
        if !ids.contains(&dragged) {
            return false;
        }
        ids.retain(|&other| other != dragged);
        let Some(at) = ids.iter().position(|&other| other == id) else {
            return false;
        };
        ids.insert(if after { at + 1 } else { at }, dragged);
        let order = ids.clone();
        drop(ids);
        apply(&window, &section, &order);
        true
    });
    row.add_controller(target);
    row
}

fn apply(window: &Rc<Window>, section: &Section, order: &[i64]) {
    reorder_rows(&section.list, order);
    move_buttons::update_ends(&section.list);
    if let Err(err) = window.store.borrow().set_sidebar_order(section.kind, order) {
        log::warn!("Could not save the sidebar order: {err}");
    }
    let window = window.clone();
    glib::idle_add_local_once(move || window.changed());
}

fn reorder_rows(list: &gtk::ListBox, order: &[i64]) {
    let mut rows = Vec::new();
    while let Some(child) = list.first_child() {
        list.remove(&child);
        rows.push(child);
    }
    for id in order {
        if let Some(row) = rows.iter().find(|row| row.widget_name() == id.to_string()) {
            list.append(row);
        }
    }
}
