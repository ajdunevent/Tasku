use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use pango::prelude::FontMapExt;

use tasku::config::PKGDATADIR;

const FAMILY: &str = "Material Symbols Outlined";
const TABLE: &str = "/net/dunevent/Tasku/icons.tsv";
const LEGACY_PREFIX: &str = "gmo_";

thread_local! {
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static CODEPOINTS: RefCell<Option<Rc<HashMap<String, char>>>> = const { RefCell::new(None) };
}

struct Entry {
    name: String,
    symbol: char,
    categories: Vec<String>,
    tags: Vec<String>,
}

fn table() -> String {
    gio::resources_lookup_data(TABLE, gio::ResourceLookupFlags::NONE)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok())
        .unwrap_or_default()
}

fn entries() -> Vec<Entry> {
    table()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next()?.to_owned();
            let symbol = char::from_u32(u32::from_str_radix(fields.next()?, 16).ok()?)?;
            let list = |field: Option<&str>| {
                field
                    .unwrap_or_default()
                    .split(',')
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .collect()
            };
            let categories = list(fields.next());
            let tags = list(fields.next());
            Some(Entry {
                name,
                symbol,
                categories,
                tags,
            })
        })
        .collect()
}

pub fn register_font() {
    if REGISTERED.replace(true) {
        return;
    }
    let path = format!("{PKGDATADIR}/fonts/material-symbols-outlined.ttf");
    let Some(map) = gtk::Label::new(None).pango_context().font_map() else {
        return;
    };
    if let Err(err) = map.add_font_file(&path) {
        log::warn!("Could not load the icon font {path}: {err}");
    }
}

fn codepoints() -> Rc<HashMap<String, char>> {
    CODEPOINTS.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                Rc::new(
                    entries()
                        .into_iter()
                        .map(|entry| (entry.name, entry.symbol))
                        .collect(),
                )
            })
            .clone()
    })
}

pub fn symbol(name: &str) -> Option<char> {
    if name.is_empty() {
        return None;
    }
    codepoints()
        .get(name.strip_prefix(LEGACY_PREFIX).unwrap_or(name))
        .copied()
}

pub const LIST: &str = "list";
pub const LABEL: &str = "label";
pub const PLACE: &str = "place";

/// The icon, or `fallback` when it is unset or unknown.
pub fn icon_or(name: &str, fallback: &str, color: &str) -> gtk::Widget {
    icon(name, color)
        .or_else(|| icon(fallback, color))
        .unwrap_or_else(|| gtk::Image::from_icon_name("image-missing-symbolic").upcast())
}

/// Pango markup for an icon inside other text, such as a row subtitle.
pub fn inline_markup(name: &str, fallback: &str, color: &str) -> String {
    let Some(symbol) = symbol(name).or_else(|| symbol(fallback)) else {
        return String::new();
    };
    register_font();
    let color = if gtk::gdk::RGBA::parse(color).is_ok() {
        format!(" foreground=\"{}\"", glib::markup_escape_text(color))
    } else {
        String::new()
    };
    format!(
        "<span font_family=\"{FAMILY}\" size=\"larger\" rise=\"-2pt\"{color}>{}</span>",
        glib::markup_escape_text(&symbol.to_string())
    )
}

fn markup(symbol: char, color: &str) -> String {
    let text = glib::markup_escape_text(&symbol.to_string());
    if gtk::gdk::RGBA::parse(color).is_ok() {
        format!(
            "<span foreground=\"{}\">{text}</span>",
            glib::markup_escape_text(color)
        )
    } else {
        text.to_string()
    }
}

/// None for an icon name the font lacks, so callers fall back to their own.
pub fn icon(name: &str, color: &str) -> Option<gtk::Widget> {
    let symbol = symbol(name)?;
    register_font();
    Some(
        gtk::Label::builder()
            .use_markup(true)
            .label(markup(symbol, color))
            .css_classes(["symbol"])
            .valign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Img)
            .build()
            .upcast(),
    )
}

pub fn chooser(icon_name: &str) -> (gtk::Button, Rc<RefCell<String>>) {
    let choice = Rc::new(RefCell::new(icon_name.to_owned()));
    let button = gtk::Button::builder()
        .tooltip_text(gettext("Icon"))
        .halign(gtk::Align::Center)
        .build();
    let show = {
        let button = button.downgrade();
        move |name: &str| {
            let Some(button) = button.upgrade() else {
                return;
            };
            let row = gtk::Box::builder().spacing(6).build();
            match symbol(name) {
                Some(symbol) => {
                    register_font();
                    row.append(
                        &gtk::Label::builder()
                            .label(symbol.to_string())
                            .css_classes(["symbol"])
                            .build(),
                    );
                }
                None => row.append(&gtk::Image::from_icon_name("image-x-generic-symbolic")),
            }
            row.append(&gtk::Label::new(Some(&if name.is_empty() {
                gettext("Choose Icon")
            } else {
                gettext("Change Icon")
            })));
            button.set_child(Some(&row));
        }
    };
    show(icon_name);
    {
        let choice = choice.clone();
        button.connect_clicked(move |button| {
            let choice = choice.clone();
            let show = show.clone();
            let current = choice.borrow().clone();
            pick(button, &current, move |name| {
                show(&name);
                choice.replace(name);
            });
        });
    }
    (button, choice)
}

pub fn pick(parent: &impl IsA<gtk::Widget>, current: &str, done: impl Fn(String) + 'static) {
    register_font();
    let entries = Rc::new(entries());
    let mut categories: Vec<String> = entries
        .iter()
        .flat_map(|entry| entry.categories.iter().cloned())
        .collect();
    categories.sort();
    categories.dedup();

    let search = gtk::SearchEntry::builder()
        .placeholder_text(gettext("Search Icons"))
        .hexpand(true)
        .build();
    let mut labels = vec![gettext("All Icons")];
    labels.extend(categories.iter().map(|c| c.replace('&', " & ")));
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let category = gtk::DropDown::from_strings(&label_refs);

    let model = gtk::StringList::new(&[]);
    let mut browsable: Vec<&Entry> = entries
        .iter()
        .filter(|entry| !entry.categories.is_empty())
        .collect();
    browsable.sort_by(|a, b| (&a.categories[0], &a.name).cmp(&(&b.categories[0], &b.name)));
    for entry in browsable {
        model.append(&entry.name);
    }
    let index: Rc<HashMap<String, usize>> = Rc::new(
        entries
            .iter()
            .enumerate()
            .map(|(i, entry)| (entry.name.clone(), i))
            .collect(),
    );
    let filter = {
        let entries = entries.clone();
        let index = index.clone();
        let search = search.downgrade();
        let category = category.downgrade();
        let categories = categories.clone();
        gtk::CustomFilter::new(move |item| {
            let (Some(search), Some(category)) = (search.upgrade(), category.upgrade()) else {
                return true;
            };
            let Some(name) = item.downcast_ref::<gtk::StringObject>().map(|s| s.string()) else {
                return false;
            };
            let Some(entry) = index.get(name.as_str()).map(|&i| &entries[i]) else {
                return false;
            };
            let selected = category.selected() as usize;
            if selected > 0
                && !categories
                    .get(selected - 1)
                    .is_some_and(|wanted| entry.categories.contains(wanted))
            {
                return false;
            }
            let query = search.text().trim().to_lowercase();
            query.is_empty()
                || entry.name.contains(&query)
                || entry.name.replace('_', " ").contains(&query)
                || entry.tags.iter().any(|tag| tag.contains(&query))
        })
    };
    let filtered = gtk::FilterListModel::new(Some(model), Some(filter.clone()));
    let selection = gtk::NoSelection::new(Some(filtered));

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_child(Some(
            &gtk::Label::builder()
                .css_classes(["symbol", "large"])
                .width_request(48)
                .height_request(48)
                .build(),
        ));
    });
    {
        let entries = entries.clone();
        let index = index.clone();
        let current = current.to_owned();
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(label), Some(name)) = (
                item.child().and_downcast::<gtk::Label>(),
                item.item()
                    .and_downcast::<gtk::StringObject>()
                    .map(|s| s.string()),
            ) else {
                return;
            };
            if let Some(entry) = index.get(name.as_str()).map(|&i| &entries[i]) {
                label.set_label(&entry.symbol.to_string());
                let title = entry.name.replace('_', " ");
                label.set_tooltip_text(Some(&title));
                label.update_property(&[gtk::accessible::Property::Label(&title)]);
                if entry.name == current {
                    label.add_css_class("accent");
                } else {
                    label.remove_css_class("accent");
                }
            }
        });
    }
    let grid = gtk::GridView::builder()
        .model(&selection)
        .factory(&factory)
        .single_click_activate(true)
        .max_columns(12)
        .min_columns(4)
        .css_classes(["icon-grid"])
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&grid)
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("edit-find-symbolic")
        .title(gettext("No Icons Found"))
        .css_classes(["compact"])
        .vexpand(true)
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&scrolled, Some("grid"));
    stack.add_named(&empty, Some("empty"));

    let none = gtk::Button::builder()
        .label(gettext("_No Icon"))
        .use_underline(true)
        .build();
    let header = adw::HeaderBar::new();
    header.pack_start(&none);
    let bar = gtk::Box::builder()
        .spacing(6)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .build();
    bar.append(&search);
    bar.append(&category);
    let toolbar = adw::ToolbarView::builder().content(&stack).build();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&bar);
    let dialog = adw::Dialog::builder()
        .title(gettext("Icon"))
        .content_width(420)
        .content_height(560)
        .child(&toolbar)
        .build();

    let refilter = {
        let filter = filter.clone();
        let selection = selection.clone();
        let stack = stack.downgrade();
        move || {
            filter.changed(gtk::FilterChange::Different);
            if let Some(stack) = stack.upgrade() {
                stack.set_visible_child_name(if selection.n_items() > 0 {
                    "grid"
                } else {
                    "empty"
                });
            }
        }
    };
    {
        let refilter = refilter.clone();
        search.connect_search_changed(move |_| refilter());
    }
    category.connect_selected_notify(move |_| refilter());

    let done = Rc::new(done);
    {
        let done = done.clone();
        let weak = dialog.downgrade();
        grid.connect_activate(move |grid, position| {
            let name = grid
                .model()
                .and_then(|model| model.item(position))
                .and_downcast::<gtk::StringObject>()
                .map(|s| s.string().to_string());
            if let Some(name) = name {
                done(name);
            }
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        });
    }
    {
        let weak = dialog.downgrade();
        none.connect_clicked(move |_| {
            done(String::new());
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        });
    }
    dialog.set_focus(Some(&search));
    dialog.present(Some(parent));
}
