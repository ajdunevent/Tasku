# Roadmap

## Stretch goals after 1.0

- Google Tasks accounts, through Google's Tasks API and an OAuth client registered with Google.
- Microsoft To Do accounts, through Microsoft Graph and an app registered in Azure.
- EteSync accounts, through the `etebase` crate.

## Ideas to revisit

- Parse the add bar with Tasks.org's quick-add rules: `#tag` and `@tag`, `!` to `!!!` for priority, dates and times such as "friday" or "5pm", and repeats such as "every 2 weeks".
- Reorder tasks without dragging, among siblings, when sorted by hand: Move Up and Move Down in the editor's menu, or up and down buttons in the selection bar when one task is selected, with less-used buttons moved to an overflow menu.
