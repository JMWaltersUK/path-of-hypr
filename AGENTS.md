# AGENTS.md: `path-of-hypr` Ground Rules

## Core Principles
**`path-of-hypr` must be lightweight, slick, fast, customizable, and above all else: USEFUL.**

We are building this **for the user**. Every design, UI, and architecture decision should optimize for real in-game Path of Exile 2 flow:
pick up an item, press the configured hotkey, glance at what the trade site thinks it is worth, and get right back to playing.

---

## UI & UX Guidelines

### 1. Minimalistic & Instant by Default
- Keep the overlay compact, scannable, and free of visual noise.
- The primary view should answer *"what is this worth?"* immediately on open. Do not bury the price estimate behind menus, tabs, or walls of text.
- Preserve instant keyboard dismissal (e.g., cancel key or hotkey toggle) so keyboard focus returns to Path of Exile 2 with zero friction.
- Keep warnings non-focusing and click-through (`Layer::Overlay`, `KeyboardMode::None`, empty Cairo input region) so gameplay is never interrupted.

### 2. Customizability (Built for the User)
- Work great out of the box with sensible defaults, while keeping key behaviors user-configurable (hotkeys, copy shortcuts, target window classes, timeouts, default affix filter ranges, overlay layout/sizing, etc.) via `config.toml` and Hyprland config.
- Never hardcode user preferences or assumptions when a clean typed `Config` option makes it adaptable.

### 3. Affix Checkboxes with Smart Defaults
- Item affixes should be presented cleanly with **checkboxes** and **sensible default min/max filter values** pre-selected so a single hotkey press produces a useful trade query immediately.
- Adjusting a checkbox or value should feel snappy and optional, never mandatory before seeing an initial price check.

### 4. Progressive Disclosure for Deeper Inspection
- Default to the essentials (item header, quick price summary, key affixes).
- Provide a clean, optional way to spend more time in the overlay for more information (e.g., expanding full mod details, tweaking filter ranges, or inspecting individual trade listings) without cluttering the fast path.

### 5. Consistent Gruvbox Dark Theme
- All colors and styling live in `src/theme.rs` (`GruvboxPalette::DARK`). Never scatter hardcoded hex/rgba colors across UI modules.

---

## Engineering & Architecture Rules

1. **Daemon + Instant Trigger:** Keep GTK4/Wayland warm in `--daemon` mode; `--trigger` must remain near-instant via `gio::Application`.
2. **Hyprland 0.55+ Native:**
   - Use Hyprland's Lua IPC (`dispatch hl.dsp.send_shortcut(...)`) and `hyprland.lua` (`hl.*` API).
   - Open `.socket.sock` per command and drop it immediately after reading.
3. **Self-Contained Project:** Keep build artifacts and scripts self-contained in this repository. Do not install binaries into user-global directories outside what is strictly required for the Hyprland daemon config (`~/.config/hypr/config/path-of-hypr.lua`) and optional user config (`~/.config/path-of-hypr/config.toml`).
4. **Modular & Testable:**
   - Keep pure domain logic (config validation, Hyprland IPC parsing, item parsing, trade query building, clipboard validation) decoupled from GTK4/Wayland side effects and covered by `cargo test` unit tests.
   - Keep modules small, focused, and single-responsibility.
5. **Explicit Error Handling:** Use `thiserror` / `anyhow` and `tracing`. Never use `.unwrap()`, `.expect()`, or silent error-swallowing on fallible I/O, IPC, network, or clipboard operations.
6. **Workflow:** Run `cargo test` after changes and use `./start.sh` to rebuild, verify Hyprland Lua config, reload Hyprland, and restart the detached daemon (logs: `$XDG_RUNTIME_DIR/path-of-hypr.log`).
7. **No Em-Dashes:** Em-dashes are strictly forbidden across the entire project (code, UI strings, comments, docs, and commit messages). Use hyphens (`-`), colons, commas, or periods instead.
