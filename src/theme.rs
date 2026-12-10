use gtk4::{CssProvider, gdk};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GruvboxPalette {
    pub bg0_hard: &'static str,
    pub bg0: &'static str,
    pub bg0_soft: &'static str,
    pub bg1: &'static str,
    pub bg2: &'static str,
    pub bg3: &'static str,
    pub bg4: &'static str,
    pub fg0: &'static str,
    pub fg1: &'static str,
    pub fg2: &'static str,
    pub fg3: &'static str,
    pub fg4: &'static str,
    pub red: &'static str,
    pub red_bright: &'static str,
    pub green: &'static str,
    pub green_bright: &'static str,
    pub yellow: &'static str,
    pub yellow_bright: &'static str,
    pub blue: &'static str,
    pub blue_bright: &'static str,
    pub purple: &'static str,
    pub purple_bright: &'static str,
    pub aqua: &'static str,
    pub aqua_bright: &'static str,
    pub orange: &'static str,
    pub orange_bright: &'static str,
    pub gray: &'static str,
}

impl GruvboxPalette {
    pub const DARK: Self = Self {
        bg0_hard: "#1d2021",
        bg0: "#282828",
        bg0_soft: "#32302f",
        bg1: "#3c3836",
        bg2: "#504945",
        bg3: "#665c54",
        bg4: "#7c6f64",
        fg0: "#fbf1c7",
        fg1: "#ebdbb2",
        fg2: "#d5c4a1",
        fg3: "#bdae93",
        fg4: "#a89984",
        red: "#cc241d",
        red_bright: "#fb4934",
        green: "#98971a",
        green_bright: "#b8bb26",
        yellow: "#d79921",
        yellow_bright: "#fabd2f",
        blue: "#458588",
        blue_bright: "#83a598",
        purple: "#b16286",
        purple_bright: "#d3869b",
        aqua: "#689d6a",
        aqua_bright: "#8ec07c",
        orange: "#d65d0e",
        orange_bright: "#fe8019",
        gray: "#928374",
    };

    pub fn to_css(&self) -> String {
        format!(
            r#"
window.poe2-overlay-window,
window.poe2-toast-window {{
    background-color: transparent;
}}

.poe2-overlay-card {{
    background-color: alpha({bg0}, 0.90);
    border: 1px solid alpha({yellow}, 0.85);
    border-radius: 10px;
    padding: 16px;
    box-shadow: 0 12px 32px alpha({bg0_hard}, 0.82);
}}

.poe2-overlay-title {{
    color: {yellow_bright};
    font-size: 15px;
    font-weight: 700;
}}

.poe2-overlay-hint {{
    color: {fg4};
    font-size: 12px;
}}

.poe2-overlay-hint-locked {{
    color: {orange_bright};
    font-size: 12px;
    font-weight: 600;
}}

.poe2-header-button {{
    background-color: {bg1};
    color: {fg2};
    border: 1px solid {bg3};
    border-radius: 6px;
    padding: 3px 10px;
    font-size: 12px;
    font-weight: 600;
    min-height: 0;
}}

.poe2-header-button:hover {{
    background-color: {bg2};
    color: {fg0};
    border-color: {yellow};
}}

.poe2-overlay-separator {{
    background-color: alpha({bg3}, 0.75);
    min-height: 1px;
    margin-top: 10px;
    margin-bottom: 10px;
}}

.poe2-vertical-separator {{
    background-color: alpha({bg3}, 0.80);
    min-width: 1px;
    margin-top: 4px;
    margin-bottom: 4px;
}}

.poe2-item-left-col {{
    border-right: 1px solid alpha({bg3}, 0.80);
    padding-right: 12px;
}}

.poe2-overlay-item-text {{
    color: {fg1};
    font-family: monospace;
    font-size: 13px;
}}

.poe2-overlay-item-text selection {{
    background-color: {bg2};
    color: {fg0};
}}

scrollbar slider {{
    background-color: alpha({bg3}, 0.80);
    border-radius: 999px;
    min-width: 6px;
}}

scrollbar slider:hover {{
    background-color: {bg4};
}}

.poe2-toast-card {{
    background-color: alpha({bg0_soft}, 0.90);
    border: 1px solid alpha({red_bright}, 0.85);
    border-radius: 8px;
    padding: 12px 18px;
    box-shadow: 0 8px 24px alpha({bg0_hard}, 0.78);
}}

.poe2-toast-label {{
    color: {fg0};
    font-size: 13px;
    font-weight: 600;
}}

.poe2-settings-section {{
    color: {yellow_bright};
    font-size: 12px;
    font-weight: 700;
    margin-top: 4px;
}}

.poe2-settings-label {{
    color: {fg2};
    font-size: 13px;
}}

.poe2-settings-entry {{
    background-color: alpha({bg1}, 0.85);
    color: {fg0};
    border: 1px solid {bg3};
    border-radius: 6px;
    padding: 4px 8px;
    caret-color: {yellow_bright};
}}

.poe2-settings-entry:focus {{
    border-color: {yellow_bright};
}}

.poe2-settings-dropdown button {{
    background-color: alpha({bg1}, 0.85);
    color: {fg0};
    border: 1px solid {bg3};
    border-radius: 6px;
    padding: 4px 8px;
}}

.poe2-settings-dropdown button:hover {{
    background-color: {bg2};
    border-color: {yellow};
}}

.poe2-settings-status-ok {{
    color: {green_bright};
    font-size: 12px;
}}

.poe2-settings-status-err {{
    color: {red_bright};
    font-size: 12px;
}}

.poe2-btn-primary {{
    background-color: {yellow};
    color: {bg0_hard};
    border: 1px solid {yellow_bright};
    border-radius: 6px;
    padding: 6px 14px;
    font-size: 13px;
    font-weight: 700;
}}

.poe2-btn-primary:hover {{
    background-color: {yellow_bright};
}}

.poe2-btn-secondary {{
    background-color: {bg1};
    color: {fg1};
    border: 1px solid {bg3};
    border-radius: 6px;
    padding: 6px 14px;
    font-size: 13px;
    font-weight: 600;
}}

.poe2-btn-secondary:hover {{
    background-color: {bg2};
    color: {fg0};
}}

.poe2-rate-row {{
    margin-top: 4px;
    margin-bottom: 4px;
}}

.poe2-rate-label {{
    color: {fg4};
    font-size: 11px;
    font-weight: 600;
}}

progressbar.poe2-rate-bar trough {{
    background-color: {bg1};
    border: 1px solid {bg2};
    border-radius: 6px;
    min-height: 20px;
}}

progressbar.poe2-rate-bar progress {{
    border-radius: 5px;
    min-height: 18px;
}}

.poe2-rate-bar-text {{
    color: {fg0};
    font-size: 11px;
    font-weight: 700;
    text-shadow: 0 1px 3px alpha({bg0_hard}, 0.95), 0 0 2px alpha({bg0_hard}, 0.85);
}}

progressbar.poe2-rate-green progress {{
    background-color: {green};
}}

progressbar.poe2-rate-yellow progress {{
    background-color: {yellow};
}}

progressbar.poe2-rate-red progress {{
    background-color: {red};
}}

.poe2-item-top-section {{
    background-color: alpha({bg1}, 0.52);
    border-radius: 8px;
    border-bottom: 1px solid alpha({bg3}, 0.90);
    padding: 10px;
}}

.poe2-item-icon-frame {{
    background-color: alpha({bg1}, 0.80);
    border: 1px solid {bg3};
    border-radius: 8px;
    padding: 4px;
}}

.poe2-item-icon-placeholder {{
    color: {fg4};
    font-size: 11px;
}}

.poe2-item-meta-name {{
    color: {yellow_bright};
    font-size: 14px;
    font-weight: 700;
}}

.poe2-item-meta-base {{
    color: {fg3};
    font-size: 12px;
}}

.poe2-section-divider-line {{
    background-color: alpha({bg3}, 0.85);
    min-height: 1px;
}}

.poe2-section-divider-label {{
    color: {fg3};
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.5px;
}}

.poe2-affix-row {{
    background-color: alpha({bg1}, 0.74);
    border: 1px solid alpha({bg2}, 0.90);
    border-radius: 6px;
    padding: 4px 8px;
}}

.poe2-affix-label {{
    color: {fg1};
    font-size: 12px;
}}

.poe2-tier-badge {{
    background-color: {bg2};
    color: {aqua_bright};
    border-radius: 4px;
    padding: 1px 5px;
    font-size: 11px;
    font-weight: 700;
}}

.poe2-bound-entry {{
    background-color: alpha({bg0_hard}, 0.80);
    color: {fg0};
    border: 1px solid {bg3};
    border-radius: 4px;
    padding: 2px 6px;
    font-size: 12px;
    min-height: 24px;
    min-width: 54px;
}}

.poe2-bound-entry:focus {{
    border-color: {yellow_bright};
}}

.poe2-bound-entry-compact {{
    min-width: 44px;
    padding: 2px 4px;
}}

.poe2-listing-row {{
    background-color: alpha({bg1}, 0.78);
    border: 1px solid alpha({bg2}, 0.90);
    border-radius: 6px;
    padding: 6px 10px;
}}

.poe2-listing-price {{
    color: {yellow_bright};
    font-size: 13px;
    font-weight: 700;
}}

.poe2-listing-meta {{
    color: {fg3};
    font-size: 11px;
}}

.poe2-listing-name {{
    color: {fg1};
    font-size: 12px;
    font-weight: 600;
}}

.poe2-badge-instant {{
    background-color: alpha({aqua}, 0.25);
    color: {aqua_bright};
    border: 1px solid alpha({aqua_bright}, 0.65);
    border-radius: 4px;
    padding: 2px 6px;
    font-size: 10px;
    font-weight: 700;
}}

.poe2-badge-in-person {{
    background-color: alpha({bg2}, 0.80);
    color: {fg3};
    border: 1px solid {bg3};
    border-radius: 4px;
    padding: 2px 6px;
    font-size: 10px;
    font-weight: 600;
}}

.poe2-results-placeholder {{
    color: {fg4};
    font-size: 16px;
    font-weight: 600;
}}

.poe2-summary-banner {{
    background-color: alpha({bg1}, 0.88);
    color: {yellow_bright};
    border: 1px solid alpha({yellow}, 0.55);
    border-radius: 6px;
    padding: 5px 10px;
    font-size: 12px;
    font-weight: 700;
}}

.poe2-ninja-ref-banner {{
    background-color: alpha({aqua}, 0.16);
    color: {aqua_bright};
    border: 1px solid alpha({aqua_bright}, 0.50);
    border-radius: 6px;
    padding: 4px 8px;
    font-size: 11px;
    font-weight: 600;
}}

.poe2-listing-age {{
    color: {fg4};
    font-size: 10px;
}}

.poe2-listing-mods-box {{
    border-top: 1px solid alpha({bg3}, 0.65);
    margin-top: 6px;
    padding-top: 6px;
}}

.poe2-listing-mod-line {{
    color: {fg2};
    font-size: 11px;
}}

.poe2-whisper-btn {{
    background-color: {bg2};
    color: {fg0};
    border: 1px solid {bg3};
    border-radius: 4px;
    padding: 3px 8px;
    font-size: 11px;
    font-weight: 600;
    min-height: 0;
}}

.poe2-whisper-btn:hover {{
    background-color: {yellow};
    color: {bg0_hard};
    border-color: {yellow_bright};
}}
"#,
            bg0_hard = self.bg0_hard,
            bg0 = self.bg0,
            bg0_soft = self.bg0_soft,
            bg1 = self.bg1,
            bg2 = self.bg2,
            bg3 = self.bg3,
            bg4 = self.bg4,
            fg0 = self.fg0,
            fg1 = self.fg1,
            fg2 = self.fg2,
            fg3 = self.fg3,
            fg4 = self.fg4,
            yellow = self.yellow,
            yellow_bright = self.yellow_bright,
            red = self.red,
            red_bright = self.red_bright,
            green = self.green,
            green_bright = self.green_bright,
            aqua = self.aqua,
            aqua_bright = self.aqua_bright,
            orange_bright = self.orange_bright,
        )
    }
}

pub fn load_css() {
    let provider = CssProvider::new();
    provider.load_from_string(&GruvboxPalette::DARK.to_css());
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gruvbox_css_contains_palette_colors() {
        let css = GruvboxPalette::DARK.to_css();
        assert!(css.contains(GruvboxPalette::DARK.bg0));
        assert!(css.contains(GruvboxPalette::DARK.fg1));
        assert!(css.contains(GruvboxPalette::DARK.yellow_bright));
        assert!(css.contains(GruvboxPalette::DARK.red_bright));
    }
}
