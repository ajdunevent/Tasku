# Developing Tasku

## Building

```sh
build-aux/dev.sh
```

builds a development Flatpak with the GNOME 51 SDK. Without Flatpak:

```sh
meson setup _build -Dprofile=development
ninja -C _build install
```

## How it runs

Tasku runs as two processes, plus one for sync.

- `tasku` is the window, and exits when it closes.
- `tasku-service` has no GTK and delivers reminders in the background. It
  owns the app ID, so notification actions reach it, and it can wake the
  device from suspend through [waked](https://gitlab.com/seath1/waked).
- `tasku-sync` runs for each sync and exits, so the background service
  stays small.

Lists can stay on the device or sync over CalDAV: Tasks.org accounts with
an app password, any CalDAV server, and WebDAV or Nextcloud accounts from
GNOME Online Accounts. A task's place syncs as its `GEO` property, and its
discreet title as `X-TASKU-DISCREET-TITLE`. Snoozing and dismissing sync as
`X-MOZ-SNOOZE-TIME` and `X-MOZ-LASTACK`, which the Tasks.org Android app and
Thunderbird also use.

Location reminders follow location through the portal only while an open
task has a place. Places are picked on an OpenStreetMap map, with search
and address lookup through Nominatim.

Timers, comments, and attachments stay on the device.
