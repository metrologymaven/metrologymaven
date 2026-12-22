# Installed Metrology Maven apps

The package builders and the “Open in” menu use the same [registration map](registration.toml).
Each active ID in [apps.toml](../apps.toml) has one row. Bundle IDs, Windows keys
and desktop filenames must each be unique, including when compared without ASCII case.

An entry identifies an app by its map ID, installed product version (without the
release tag's leading `v`), absolute executable path and scope (`user` or `machine`).
The app manifest `app.toml` lives beside the executable. Read registration data
offline without contacting an app, starting it or running a shell command.

Keep the two scopes separate. **User wins over machine** for the same app, even
when the machine version is newer. Two entries for the same app at the same scope
are ambiguous and fail the check. Removing the user entry reveals the machine
entry. On upgrade or uninstall, change only that app's entries in the affected scope.

## Project files

Offer every installed app as an Open With handler for the project-container
extension defined by [CORE.PRJ](../spec/core/prj/NODE.md). The package builders
share that extension. Leave the user's chosen default and all other handlers intact.
Each handler receives the project path as one argument.

### Windows

Append the row's `win_key` to `HKEY_CURRENT_USER` for a per-user install or
`HKEY_LOCAL_MACHINE` for a machine install. The key identifies the app. Store
`version`, `exe` and `scope` as named `REG_SZ` values. If `id` is present it
must match the mapped ID. The executable is a local drive-absolute path
such as `C:\Program Files\Metrology Maven\Report\report.exe` without arguments.

Under the same hive's `Software\Classes` register an app-specific ProgID with
a quoted executable and quoted `"%1"` argument for the open verb. Add only
that ProgID to the extension's `OpenWithProgids`. Remove only that app's value
and ProgID on uninstall.

### macOS

Find all matching application URLs by the row's `bundle_id` through Launch Services.
Read `CFBundleIdentifier`, `CFBundleShortVersionString` and `CFBundleExecutable`
from the bundle's Info.plist. Resolve the executable under `Contents/MacOS`.
A bundle in the user's Applications directory is user-scoped and one in
`/Applications` is machine-scoped. Advertise the shared project document type
in `CFBundleDocumentTypes` with `LSItemContentTypes` and an editor role.
All app bundles reference the same type identifier `io.metrologymaven.project`.

### Linux

Use `$XDG_DATA_HOME` (default `~/.local/share`) for user scope and
`/usr/share` for machine scope. Below that data root, write
`metrologymaven/apps.d/<id>.toml`. A user entry could be

```toml
id = "report"
version = "1.4.0"
exe = "/home/ava/.local/bin/fid-report"
scope = "user"
```

Install `applications/<desktop_file>` below the same root. The shared MIME
definition maps the project extension to `application/x-metrologymaven-project`.
Include this type in each app's desktop entry. For example

```ini
[Desktop Entry]
Type=Application
Name=Metrology Maven Report
Exec=/home/ava/.local/bin/fid-report %f
MimeType=application/x-metrologymaven-project;
```

Use a double-quoted executable path if it includes spaces. Use the same path as
`exe` and the single-file field code `%f`. Do not replace the list of default
applications.

## Offline conformance check

```sh
cargo xtask rel reg-check --apps apps.toml --registration packaging/registration.toml
```

The command validates the map. Add one of these options for an installation
snapshot.

- `--installed <root>` reads the Linux data roots staged at `<root>/.local/share`
  and `<root>/usr/share`. Stage a custom XDG data home at the first location.
  Include the desktop entries for both scopes so the checker can verify the
  executable and project MIME association for each registration.
- `--win-export <file>` reads a Windows Registry Editor Version 5.00 export in
  UTF-16LE with BOM or UTF-8. Export the two app-key branches together to
  check precedence. Registry strings use escaped backslashes. This check covers
  app discovery values. The installer smoke tests cover the OS's file associations.

The checker never follows an entry's executable. It prints each effective entry
in app ID order as `id version scope exe`. Errors use `REG-MISSING-APP` for a
map mismatch, `REG-DUPLICATE` for collisions and `REG-ENTRY-FIELD` for malformed
or inaccessible data. TOML and desktop inputs are limited to 1 MiB each and
registry exports to 4 MiB. An installation snapshot must contain a registration.
