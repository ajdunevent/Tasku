# Tasku

A task manager for Linux phones, built with GTK 4 and libadwaita. It follows
the shape of [Tasks.org](https://tasks.org) for Android: lists, tags,
subtasks, due and start dates, priorities, reminders, repeating tasks, saved
filters, location reminders, timers and estimates, comments, and attachments.
As on Android, timers, comments, and attachments stay on the device.

Tasku runs as two processes, plus one for sync. `tasku` is the window and exits when it closes.
`tasku-service` has no GTK and delivers reminders in the background; it can
wake the device from suspend through [waked](https://gitlab.com/seath1/waked).

## Status

Lists can stay on the device or sync over CalDAV: Tasks.org accounts with an
app password, any CalDAV server, and WebDAV or Nextcloud accounts from GNOME
Online Accounts. Sync runs in a short-lived `tasku-sync` process, so the
background service stays small.

Reminders that fire stay in a Reminders drawer, opened from the header bar,
until they are completed, snoozed, or dismissed there. Each notification has
Complete and Snooze buttons, and opens the drawer when tapped. Past a set number, reminders are
combined into one notification.

Location reminders fire on arriving at or leaving a place. The service follows
location through the portal only while an open task has a place. Places are
picked on an OpenStreetMap map, with search and address lookup through
Nominatim, and a task's place syncs as its `GEO` property.

## Building

```sh
build-aux/dev.sh
```

builds a development Flatpak with the GNOME 51 SDK. Without Flatpak:

```sh
meson setup _build -Dprofile=development
ninja -C _build install
```

## License

GPL-3.0-only. Tasku is a port of Tasks.org, which is licensed under the
GPL version 3.
