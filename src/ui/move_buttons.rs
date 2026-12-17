use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;

/// Up and down buttons for a reorderable row. `step` gets -1 or 1.
pub fn buttons(step: impl Fn(i32) + 'static) -> gtk::Box {
    let step = Rc::new(step);
    let buttons = gtk::Box::builder().valign(gtk::Align::Center).build();
    for (name, icon, tooltip, by) in [
        ("move-up", "pan-up-symbolic", gettext("Move Up"), -1),
        ("move-down", "pan-down-symbolic", gettext("Move Down"), 1),
    ] {
        let button = gtk::Button::builder()
            .name(name)
            .icon_name(icon)
            .tooltip_text(tooltip)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let step = step.clone();
        button.connect_clicked(move |_| step(by));
        buttons.append(&button);
    }
    buttons
}

/// Turns off the buttons that would move a row past either end of `list`.
pub fn update_ends(list: &gtk::ListBox) {
    let rows: Vec<gtk::Widget> =
        std::iter::successors(list.first_child(), |row| row.next_sibling()).collect();
    let last = rows.len().saturating_sub(1);
    for (index, row) in rows.iter().enumerate() {
        if let Some(up) = find(row, "move-up") {
            up.set_sensitive(index > 0);
        }
        if let Some(down) = find(row, "move-down") {
            down.set_sensitive(index < last);
        }
    }
}

fn find(widget: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if widget.widget_name() == name {
        return Some(widget.clone());
    }
    std::iter::successors(widget.first_child(), |child| child.next_sibling())
        .find_map(|child| find(&child, name))
}

/// Moves `item` by `by` places in `order`, returning whether it moved.
pub fn shift<T: PartialEq>(order: &mut [T], item: &T, by: i32) -> bool {
    let Some(at) = order.iter().position(|other| other == item) else {
        return false;
    };
    let Some(to) = at
        .checked_add_signed(by as isize)
        .filter(|&to| to < order.len())
    else {
        return false;
    };
    order.swap(at, to);
    true
}

#[cfg(test)]
mod tests {
    use super::shift;

    #[test]
    fn shifts_within_bounds() {
        let mut order = vec![1, 2, 3];
        assert!(shift(&mut order, &2, -1));
        assert_eq!(order, [2, 1, 3]);
        assert!(shift(&mut order, &2, 1));
        assert_eq!(order, [1, 2, 3]);
        assert!(!shift(&mut order, &1, -1));
        assert!(!shift(&mut order, &3, 1));
        assert!(!shift(&mut order, &4, 1));
        assert_eq!(order, [1, 2, 3]);
    }
}
