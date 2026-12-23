# Theming

A theme sets every color in the window: chat text, the nick and mIRC palettes, hotlist and status bar, and the window chrome (header bar, sidebars, input bar, popovers and dialogs, via libadwaita's color variables). Pick one in **Preferences → Appearance**: the gallery previews each theme and applies it as soon as you click it. You can also use `/theme`.

Built-in themes: **zchat Dark** (default) and **zchat Light** (libadwaita's own chrome and your desktop accent color), **Solarized Dark/Light**, **Gruvbox Dark/Light**, **Nord**, **Dracula**, **Catppuccin Mocha/Latte**, **Tokyo Night** and **Classic Terminal** (black background, VGA colors and blue bars, like WeeChat or irssi in a terminal; looks best with the WeeChat layout).

```toml
[appearance]
theme = "system"                 # "dark" | "light" | "system"
theme_name = "nord"              # used in dark mode (default "zchat-dark")
theme_name_light = "catppuccin-latte"  # used in light mode (default "zchat-light")

[appearance.colors]              # optional overrides on top of the theme
link = "#ffcc66"
```

- `theme = "dark"` uses `theme_name`, `"light"` uses `theme_name_light`, and `"system"` switches between them as the desktop / GTK color scheme changes. Clicking a theme in the gallery fills the dark or light slot to match it.
- Any `[appearance.colors]` value overrides the theme. Empty means follow the theme. **Reset colors to theme** in Preferences clears all overrides. Configs from before themes existed are migrated automatically: values that match the old defaults become "follow the theme".
- Theme fonts (`[fonts]` in a theme) are used unless you picked your own.

## Theme files

User themes are `~/.config/zchat/themes/<id>.toml`. The file name is the id you use with `/theme <id>`, and a file with a built-in's id replaces that theme. Saving a theme file applies the change immediately. **Duplicate as custom theme…** in Preferences writes the current theme, including your overrides, to a new file you can edit. **Import…** and **Export…** copy theme files in and out.

```toml
name = "Midnight"
author = "you"
description = "Nord, but darker"
variant = "dark"                 # or "light"; guessed from the background if missing
inherits = "nord"                # optional: start from another theme
css = """
.status-bar { font-weight: bold; }
"""

[fonts]                          # optional
chat = "JetBrains Mono 11"

[colors]
background = "#0b0e14"
foreground = "#d8dee9"
link = "#ffcc66"
nicks = ["#88c0d0", "#a3be8c", "#ebcb8b", "#b48ead"]
mirc = ["#ffffff", "#000000", "#00007f", "#009300", "#ff0000", "#7f0000", "#9c009c", "#fc7f00",
        "#ffff00", "#00fc00", "#009393", "#00ffff", "#0000fc", "#ff00ff", "#7f7f7f", "#d2d2d2"]
```

Color keys (all optional; any CSS color):

| Group | Keys |
|---|---|
| Chat | `background`, `foreground`, `timestamp`, `system`, `error`, `event`, `notice`, `action`, `script`, `own_message`, `highlight_background`, `highlight_foreground`, `link`, `selection` |
| Buffer list / activity | `unread`, `unread_highlight`, `hotlist_low`, `hotlist_message`, `hotlist_private`, `hotlist_highlight` |
| Status bar | `bar_background`, `bar_foreground`, `bar_dim` |
| Window chrome | `window_background`, `window_foreground`, `sidebar_background`, `sidebar_foreground`, `headerbar_background`, `headerbar_foreground`, `input_background`, `popover_background`, `accent`, `accent_foreground`, `border`, `success`, `warning` |
| Palettes | `nicks` (any length), `mirc` (exactly 16) |

Chrome keys left out fall back to libadwaita's colors for the theme's variant.

## Custom CSS

`~/.config/zchat/style.css` loads after everything else and reloads when you save it. **Edit style.css** in Preferences creates the file with a short guide. Useful selectors: `.chat-view`, `.input-bar`, `.buffer-list`, `.user-list`, `.status-bar`, `.members-pane`, `.buflist-pane`, `.badge`, `.badge.hl`, `.nick-button`, and `.style-weechat` (set on the window in the WeeChat layout). Theme colors are available as named colors: `@zchat_chat_bg`, `@zchat_chat_fg`, `@zchat_accent`, `@zchat_sidebar_bg`, `@zchat_bar_bg`, `@zchat_input_bg`, …

## `/theme`

| Command | |
|---|---|
| `/theme` | Show the current theme and mode |
| `/theme list` | List all themes (`*` marks the active one) |
| `/theme <id or name>` | Switch theme (saved to the config) |
| `/theme reload` | Re-read theme files and style.css and report errors |
| `/theme css` | List CSS blocks added by scripts |

## Ruby

```ruby
Zchat.theme            # => { id: "nord", name: "Nord", variant: :dark, author:, description:,
                       #      source: :builtin, colors: { "link" => "#88c0d0", … }, nicks: [...], mirc: [...] }
Zchat.themes           # => [{ id:, name:, variant:, source: }, …]
Zchat.set_theme("dracula")   # like /theme dracula; applies on the next main-loop turn

# Register a theme (unknown keys raise ArgumentError); returns its id
Zchat.define_theme("Midnight", inherits: "nord", background: "#0b0e14", link: "#ffcc66",
                   nicks: %w[#88c0d0 #a3be8c #ebcb8b])

# Extra CSS on top of the theme; the same id replaces the block
id = Zchat.add_css(".status-bar { font-weight: bold; }")
Zchat.remove_css(id)
```

`Zchat.theme[:colors]` includes your `[appearance.colors]` overrides. Themes defined by scripts show up in the gallery and in `/theme list` as `script`.
