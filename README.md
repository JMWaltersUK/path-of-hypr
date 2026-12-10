# path-of-hypr

Hyprland-only Path of Exile 2 overlay daemon MVP built with Rust, GTK4, `gtk4-layer-shell`, and `wl-clipboard-rs`.

## System Prerequisites (CachyOS / Arch)

Install `gtk4` and `gtk4-layer-shell`:

```bash
sudo pacman -S gtk4 gtk4-layer-shell
```

## Build, Start & Test

Run `./start.sh` to build the release binary in-place (`target/release/path-of-hypr`), set up `~/.config/hypr/config/path-of-hypr.lua` and wire `require("config.path-of-hypr")` into `~/.config/hypr/hyprland.lua` automatically, stop any existing daemon, reload Hyprland, and launch the new daemon detached:

```bash
./start.sh
```

Or run manually:

```bash
cargo test
cargo build --release
```

## Logs

When running as `--daemon`, logs are written to `$XDG_RUNTIME_DIR/path-of-hypr.log` (typically `/run/user/$UID/path-of-hypr.log`, falling back to `/tmp/path-of-hypr.log`) as well as stderr if attached to a terminal:

```bash
tail -f "${XDG_RUNTIME_DIR:-/tmp}/path-of-hypr.log"
```

Set `RUST_LOG=debug` to increase verbosity.

## Usage

Start the background daemon (once per Hyprland session):

```bash
path-of-hypr --daemon
```

Trigger the active-window guard and item capture:

```bash
path-of-hypr --trigger
```

## Hyprland Configuration (`~/.config/hypr/hyprland.lua`)

```lua
local bin = "/path/to/path-of-hypr/target/release/path-of-hypr"

hl.on("hyprland.start", function()
    hl.exec_cmd(bin .. " --daemon")
end)

hl.bind("CTRL + D", hl.dsp.exec_cmd(bin .. " --trigger"))

hl.layer_rule({
    match = { namespace = "^path-of-hypr$" },
    no_anim = true,
    blur = true,
    ignore_alpha = 0.1,
    dim_around = true,
})

hl.layer_rule({
    match = { namespace = "^path-of-hypr-toast$" },
    no_anim = true,
    blur = true,
    ignore_alpha = 0.1,
})
```

## Configuration

Optional TOML config path: `~/.config/path-of-hypr/config.toml` (all keys are optional and fall back to built-in defaults):

```toml
[hyprland]
target_window_classes = ["steam_app_2694490", "pathofexile"]
socket_timeout_ms = 500
trigger_key = "D"

[clipboard]
pre_copy_delay_ms = 65
retry_after_ms = 180
poll_timeout_ms = 450
poll_interval_ms = 25
valid_prefixes = ["Item Class:", "Rarity:"]

[overlay]
width_percent = 60
height_percent = 80
fallback_width = 640
fallback_height = 640
margin_px = 16
deadzone_px = 48
hold_modifier = "ctrl" # "ctrl", "alt", "shift", "super", or "none"

[toast]
width = 420
top_margin_px = 48
duration_ms = 2600

[trade]
league = "Standard"
status = "available" # "available", "securable", "onlineleague", "online", or "any"
max_listings = 10
```
