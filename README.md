# Nirir Bar

A status bar for [Niri](https://github.com/niri-wm/niri) that allows
manipulation of windows and workspaces by dragging and clicking.
The status bar makes it easy to view which windows are open
on which workspaces and provides the ability to reorganize them, including
moving an app in-between existing workspaces.

![Screenshot](screenshot.png)

_Screenshot of program running_

## Features

* Displays icons for all open windows
* Click on an icon to focus that window
* Drag and drop an icon to move that window to the specified workspace
* Drag and drop an icon to move that window between two existing workspaces
  (creating a new workspace in-between)
* Configurable app launcher spawn button (specify the launcher)

## Requirements

The bar only works with [Niri](https://github.com/niri-wm/niri) as the
compositor.

### Dependencies

* `gtk4`
* `gtk4-layer-shell`

## Build and Run

```sh
cargo build
```

```sh
cargo run
```

## Usage

Run with default settings.

```sh
nirir_bar
```

Run with some settings changed.

```sh
nirir_bar --margin-vertical 25 \
          --workspace-gap 20 \
          --app-launcher-command 'rofi -show drun'
```

Spawn at startup from the Niri configuration file.

```kdl
spawn-at-startup "nirir_bar" "--app-launcher-command" "rofi -show drun"
```

## License

Nirir Bar

Copyright (C) 2026 Tanner Weber

This program is free software: you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation, either version 3 of the License, or
(at your option) any later version.

This program is distributed in the hope that it will be useful,
but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
GNU General Public License for more details.

You should have received a copy of the GNU General Public License
along with this program.  If not, see <https://www.gnu.org/licenses/>.
