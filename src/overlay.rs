use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, EventControllerKey, EventControllerMotion,
    Label, Orientation, Overlay, ProgressBar, Separator, Stack, StackTransitionType, gdk, glib,
};
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};

use crate::config::{Config, HoldModifier};
use crate::item_view::ItemView;
use crate::parser::ParsedItem;
use crate::rate_limit::{RateLimitSnapshot, RateLimitZone, RateLimiter};
use crate::settings::{SettingsUpdate, SettingsView};
use crate::trade::{
    AffixFilter, BaseSearchFilters, ExchangeSearchResult, LeagueInfo, TradeSearchResult,
};

const SETTINGS_TITLE_TEXT: &str = "Settings";
const PAGE_ITEM: &str = "item";
const PAGE_SETTINGS: &str = "settings";

pub struct PriceOverlay {
    window: ApplicationWindow,
    card: GtkBox,
    deadzone_px: i32,
    title_label: Label,
    default_title: String,
    current_item_title: Rc<RefCell<String>>,
    settings_btn: Button,
    rate_bar: ProgressBar,
    rate_bar_text: Label,
    rate_label: Label,
    stack: Stack,
    item_view: Rc<ItemView>,
    settings_view: Rc<SettingsView>,
    mouse_inside: Rc<Cell<bool>>,
    hold_modifier: Rc<Cell<HoldModifier>>,
    hide_ctx: HideContext,
}

impl PriceOverlay {
    pub fn new(
        app: &gtk4::Application,
        config: &Config,
        limiter: Arc<RateLimiter>,
        load_current_config: Rc<dyn Fn() -> Option<Config>>,
        on_save_settings: Rc<dyn Fn(SettingsUpdate) -> Result<String, String>>,
        on_search: Rc<dyn Fn(ParsedItem, Vec<AffixFilter>, BaseSearchFilters)>,
        on_exchange_search: Rc<dyn Fn(String, String, u32)>,
    ) -> Self {
        let deadzone_px = config.overlay.deadzone_px.max(config.overlay.margin_px).max(0);

        let window = ApplicationWindow::builder()
            .application(app)
            .decorated(false)
            .resizable(false)
            .default_width(config.overlay.fallback_width + deadzone_px * 2)
            .default_height(config.overlay.fallback_height + deadzone_px * 2)
            .build();

        window.add_css_class("poe2-overlay-window");
        window.init_layer_shell();
        window.set_namespace(Some(&config.application.overlay_namespace));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);

        let deadzone_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .build();

        let card = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(4)
            .width_request(config.overlay.fallback_width)
            .height_request(config.overlay.fallback_height)
            .margin_top(deadzone_px)
            .margin_bottom(deadzone_px)
            .margin_start(deadzone_px)
            .margin_end(deadzone_px)
            .build();
        card.add_css_class("poe2-overlay-card");

        let header = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(10)
            .build();

        let default_title = config.overlay.title.clone();
        let title_label = Label::builder()
            .label(&default_title)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        title_label.add_css_class("poe2-overlay-title");

        let default_hint = config.overlay.close_hint.clone();
        let hint_label = Label::builder()
            .label(&default_hint)
            .halign(Align::End)
            .build();
        hint_label.add_css_class("poe2-overlay-hint");

        let settings_btn = Button::with_label("Settings");
        settings_btn.add_css_class("poe2-header-button");
        settings_btn.set_focusable(false);

        header.append(&title_label);
        header.append(&hint_label);
        header.append(&settings_btn);

        // Rate-limit bar with 3 Gruvbox zones (<34% green, <67% yellow, <=100% red) and centered overlay text.
        let rate_row = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(8)
            .build();
        rate_row.add_css_class("poe2-rate-row");

        let rate_overlay = Overlay::builder()
            .hexpand(true)
            .valign(Align::Center)
            .build();

        let rate_bar = ProgressBar::builder()
            .hexpand(true)
            .valign(Align::Center)
            .fraction(0.0)
            .build();
        rate_bar.add_css_class("poe2-rate-bar");
        rate_bar.add_css_class("poe2-rate-green");

        let rate_bar_text = Label::builder()
            .halign(Align::Center)
            .valign(Align::Center)
            .visible(false)
            .build();
        rate_bar_text.add_css_class("poe2-rate-bar-text");

        rate_overlay.set_child(Some(&rate_bar));
        rate_overlay.add_overlay(&rate_bar_text);

        let rate_label = Label::builder()
            .label("Rate limit: 0%")
            .halign(Align::End)
            .build();
        rate_label.add_css_class("poe2-rate-label");

        rate_row.append(&rate_overlay);
        rate_row.append(&rate_label);

        let separator = Separator::new(Orientation::Horizontal);
        separator.add_css_class("poe2-overlay-separator");

        let stack = Stack::builder()
            .transition_type(StackTransitionType::None)
            .vhomogeneous(false)
            .vexpand(true)
            .build();

        let item_view = Rc::new(ItemView::new(on_search, on_exchange_search));
        let current_item_title = Rc::new(RefCell::new(default_title.clone()));

        let stack_back = stack.clone();
        let title_back = title_label.clone();
        let current_title_back = Rc::clone(&current_item_title);
        let settings_btn_back = settings_btn.clone();
        let on_back = Rc::new(move || {
            stack_back.set_visible_child_name(PAGE_ITEM);
            title_back.set_text(&current_title_back.borrow());
            settings_btn_back.set_visible(true);
        });

        let settings_view = Rc::new(SettingsView::new(config, on_save_settings, on_back));

        stack.add_named(item_view.widget(), Some(PAGE_ITEM));
        stack.add_named(settings_view.widget(), Some(PAGE_SETTINGS));
        stack.set_visible_child_name(PAGE_ITEM);

        card.append(&header);
        card.append(&rate_row);
        card.append(&separator);
        card.append(&stack);
        deadzone_box.append(&card);
        window.set_child(Some(&deadzone_box));

        let mouse_inside = Rc::new(Cell::new(false));
        let hold_modifier = Rc::new(Cell::new(config.overlay.hold_modifier));

        let title_btn = title_label.clone();
        let stack_btn = stack.clone();
        let settings_btn_self = settings_btn.clone();
        let settings_view_btn = Rc::clone(&settings_view);
        settings_btn.connect_clicked(move |_| {
            if let Some(cfg) = load_current_config() {
                settings_view_btn.load(&cfg);
            }
            title_btn.set_text(SETTINGS_TITLE_TEXT);
            settings_btn_self.set_visible(false);
            stack_btn.set_visible_child_name(PAGE_SETTINGS);
        });

        // Periodically refresh the rate-limit bar while visible so sliding-window decay and countdowns show live.
        let rate_bar_tick = rate_bar.clone();
        let rate_bar_text_tick = rate_bar_text.clone();
        let rate_label_tick = rate_label.clone();
        let win_weak_tick = window.downgrade();
        let limiter_tick = Arc::clone(&limiter);
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if let Some(win) = win_weak_tick.upgrade()
                && win.is_visible()
            {
                apply_rate_bar(
                    &rate_bar_tick,
                    &rate_bar_text_tick,
                    &rate_label_tick,
                    limiter_tick.snapshot(),
                );
            }
            glib::ControlFlow::Continue
        });

        // Entering the visible card marks the pointer as inside; leaving the outer transparent
        // deadzone (deadzone_px around all sides) triggers auto-close.
        let card_motion = EventControllerMotion::new();
        let mouse_inside_enter = Rc::clone(&mouse_inside);
        card_motion.connect_enter(move |_controller, _x, _y| {
            mouse_inside_enter.set(true);
        });
        card.add_controller(card_motion);

        let hide_ctx = HideContext {
            mouse_inside: Rc::clone(&mouse_inside),
            title_label: title_label.clone(),
            default_title: default_title.clone(),
            settings_btn: settings_btn.clone(),
            stack: stack.clone(),
        };

        let deadzone_motion = EventControllerMotion::new();
        let hide_leave = hide_ctx.clone();
        let settings_view_leave = Rc::clone(&settings_view);
        let item_view_leave = Rc::clone(&item_view);
        let window_weak_leave = window.downgrade();
        deadzone_motion.connect_leave(move |_controller| {
            // Ignore leave events triggered by opening a Settings or Currency dropdown popover.
            if settings_view_leave.has_open_dropdown() || item_view_leave.has_open_dropdown() {
                return;
            }
            if hide_leave.mouse_inside.get()
                && let Some(win) = window_weak_leave.upgrade()
            {
                hide_leave.hide(&win);
            }
        });
        deadzone_box.add_controller(deadzone_motion);

        let key_controller = EventControllerKey::new();
        let hide_esc = hide_ctx.clone();
        let window_weak_esc = window.downgrade();
        key_controller.connect_key_pressed(move |_controller, key, _keycode, _state| {
            if key == gdk::Key::Escape {
                if let Some(win) = window_weak_esc.upgrade() {
                    hide_esc.hide(&win);
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });

        let hold_mod_release = Rc::clone(&hold_modifier);
        let hide_release = hide_ctx.clone();
        let window_weak_release = window.downgrade();
        key_controller.connect_key_released(move |_controller, key, _keycode, _state| {
            if matches_hold_modifier(key, hold_mod_release.get())
                && !hide_release.mouse_inside.get()
                && let Some(win) = window_weak_release.upgrade()
            {
                hide_release.hide(&win);
            }
        });

        let hold_mod_mods = Rc::clone(&hold_modifier);
        let hide_mods = hide_ctx.clone();
        let window_weak_mods = window.downgrade();
        key_controller.connect_modifiers(move |_controller, state| {
            if !is_hold_modifier_active(state, hold_mod_mods.get())
                && !hide_mods.mouse_inside.get()
                && let Some(win) = window_weak_mods.upgrade()
            {
                hide_mods.hide(&win);
            }
            glib::Propagation::Proceed
        });
        window.add_controller(key_controller);

        // If the user already released the hold modifier before the overlay finished capturing
        // and mapping, Wayland delivers the up-to-date modifier state upon keyboard focus entry.
        let hold_mod_active = Rc::clone(&hold_modifier);
        let hide_active = hide_ctx.clone();
        window.connect_is_active_notify(move |win| {
            let current_mod = hold_mod_active.get();
            if !win.is_active() || !win.is_visible() || current_mod == HoldModifier::None {
                return;
            }
            let win_weak = win.downgrade();
            let hide_idle = hide_active.clone();
            glib::idle_add_local_once(move || {
                let Some(win) = win_weak.upgrade() else {
                    return;
                };
                if !win.is_visible() || hide_idle.mouse_inside.get() {
                    return;
                }
                if let Some(state) = WidgetExt::display(&win)
                    .default_seat()
                    .and_then(|seat| seat.keyboard())
                    .map(|keyboard| keyboard.modifier_state())
                    && !is_hold_modifier_active(state, current_mod)
                {
                    hide_idle.hide(&win);
                }
            });
        });

        Self {
            window,
            card,
            deadzone_px,
            title_label,
            default_title,
            current_item_title,
            settings_btn,
            rate_bar,
            rate_bar_text,
            rate_label,
            stack,
            item_view,
            settings_view,
            mouse_inside,
            hold_modifier,
            hide_ctx,
        }
    }

    pub fn hide_if_visible(&self) {
        if self.window.is_visible() {
            self.hide_ctx.hide(&self.window);
        }
    }

    pub fn show_currency_item(
        &self,
        item: ParsedItem,
        want_id: String,
        width_px: i32,
        height_px: i32,
        rate_snapshot: RateLimitSnapshot,
    ) {
        self.card.set_width_request(width_px);
        self.card.set_height_request(height_px);
        self.window.set_default_size(
            width_px + self.deadzone_px * 2,
            height_px + self.deadzone_px * 2,
        );

        let title = item.display_title();
        let resolved_title = if title.is_empty() {
            self.default_title.clone()
        } else {
            title
        };
        *self.current_item_title.borrow_mut() = resolved_title.clone();
        self.item_view.load_currency_item(item, want_id);
        apply_rate_bar(
            &self.rate_bar,
            &self.rate_bar_text,
            &self.rate_label,
            rate_snapshot,
        );

        self.stack.set_visible_child_name(PAGE_ITEM);
        self.title_label.set_text(&resolved_title);
        self.settings_btn.set_visible(true);

        self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        if !self.window.is_visible() {
            self.mouse_inside.set(false);
            self.window.set_visible(true);
            self.window.present();
        }
    }

    pub fn show_exchange_results(
        &self,
        result: &ExchangeSearchResult,
        stack_size: u32,
        currency_icons: &HashMap<String, Vec<u8>>,
        rate_snapshot: RateLimitSnapshot,
    ) {
        self.item_view
            .show_exchange_results(result, stack_size, currency_icons);
        apply_rate_bar(
            &self.rate_bar,
            &self.rate_bar_text,
            &self.rate_label,
            rate_snapshot,
        );
    }

    pub fn show_item(
        &self,
        item: ParsedItem,
        width_px: i32,
        height_px: i32,
        rate_snapshot: RateLimitSnapshot,
    ) {
        self.card.set_width_request(width_px);
        self.card.set_height_request(height_px);
        self.window.set_default_size(
            width_px + self.deadzone_px * 2,
            height_px + self.deadzone_px * 2,
        );

        let title = item.display_title();
        let resolved_title = if title.is_empty() {
            self.default_title.clone()
        } else {
            title
        };
        *self.current_item_title.borrow_mut() = resolved_title.clone();
        self.item_view.load_item(item);
        apply_rate_bar(
            &self.rate_bar,
            &self.rate_bar_text,
            &self.rate_label,
            rate_snapshot,
        );

        self.stack.set_visible_child_name(PAGE_ITEM);
        self.title_label.set_text(&resolved_title);
        self.settings_btn.set_visible(true);

        self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        if !self.window.is_visible() {
            self.mouse_inside.set(false);
            self.window.set_visible(true);
            self.window.present();
        }
    }

    pub fn set_leagues(&self, leagues: Vec<LeagueInfo>, preferred_league: &str) {
        self.settings_view.set_leagues(leagues, preferred_league);
    }

    pub fn set_search_status(&self, message: &str, is_error: bool) {
        self.item_view.set_status(message, is_error);
    }

    pub fn show_trade_results(
        &self,
        result: &TradeSearchResult,
        currency_icons: &HashMap<String, Vec<u8>>,
        rate_snapshot: RateLimitSnapshot,
    ) {
        self.item_view.show_results(result, currency_icons);
        apply_rate_bar(
            &self.rate_bar,
            &self.rate_bar_text,
            &self.rate_label,
            rate_snapshot,
        );
    }

    pub fn set_item_icon(&self, bytes: &[u8]) {
        self.item_view.set_icon_bytes(bytes);
    }

    pub fn update_rate_limit(&self, snapshot: RateLimitSnapshot) {
        apply_rate_bar(
            &self.rate_bar,
            &self.rate_bar_text,
            &self.rate_label,
            snapshot,
        );
    }

    pub fn set_hold_modifier(&self, modifier: HoldModifier) {
        self.hold_modifier.set(modifier);
    }
}

fn apply_rate_bar(
    bar: &ProgressBar,
    bar_text: &Label,
    label: &Label,
    snapshot: RateLimitSnapshot,
) {
    let clamped = snapshot.ratio.clamp(0.0, 1.0);
    let pct = (clamped * 100.0).round() as u32;
    bar.set_fraction(clamped);
    label.set_text(&format!("Rate limit: {pct}%"));

    if let Some(secs) = snapshot.blocked_remaining_secs {
        bar_text.set_text(&format!("Rate limited - {secs}s remaining"));
        bar_text.set_visible(true);
    } else if pct >= 100 {
        bar_text.set_text("Rate limited");
        bar_text.set_visible(true);
    } else {
        bar_text.set_visible(false);
    }

    bar.remove_css_class("poe2-rate-green");
    bar.remove_css_class("poe2-rate-yellow");
    bar.remove_css_class("poe2-rate-red");
    match RateLimitZone::from_ratio(clamped) {
        RateLimitZone::Green => bar.add_css_class("poe2-rate-green"),
        RateLimitZone::Yellow => bar.add_css_class("poe2-rate-yellow"),
        RateLimitZone::Red => bar.add_css_class("poe2-rate-red"),
    }
}

#[derive(Clone)]
struct HideContext {
    mouse_inside: Rc<Cell<bool>>,
    title_label: Label,
    default_title: String,
    settings_btn: Button,
    stack: Stack,
}

impl HideContext {
    fn hide(&self, window: &ApplicationWindow) {
        self.mouse_inside.set(false);
        self.title_label.set_text(&self.default_title);
        self.settings_btn.set_visible(true);
        self.stack.set_visible_child_name(PAGE_ITEM);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);
    }
}

pub fn matches_hold_modifier(key: gdk::Key, modifier: HoldModifier) -> bool {
    match modifier {
        HoldModifier::Ctrl => matches!(key, gdk::Key::Control_L | gdk::Key::Control_R),
        HoldModifier::Alt => matches!(
            key,
            gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Meta_L | gdk::Key::Meta_R
        ),
        HoldModifier::Shift => matches!(key, gdk::Key::Shift_L | gdk::Key::Shift_R),
        HoldModifier::Super => matches!(key, gdk::Key::Super_L | gdk::Key::Super_R),
        HoldModifier::None => false,
    }
}

pub fn is_hold_modifier_active(state: gdk::ModifierType, modifier: HoldModifier) -> bool {
    match modifier {
        HoldModifier::Ctrl => state.contains(gdk::ModifierType::CONTROL_MASK),
        HoldModifier::Alt => state.contains(gdk::ModifierType::ALT_MASK),
        HoldModifier::Shift => state.contains(gdk::ModifierType::SHIFT_MASK),
        HoldModifier::Super => state.contains(gdk::ModifierType::SUPER_MASK),
        HoldModifier::None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_configured_hold_modifier_keys() {
        assert!(matches_hold_modifier(gdk::Key::Control_L, HoldModifier::Ctrl));
        assert!(matches_hold_modifier(gdk::Key::Control_R, HoldModifier::Ctrl));
        assert!(!matches_hold_modifier(gdk::Key::Alt_L, HoldModifier::Ctrl));
        assert!(!matches_hold_modifier(gdk::Key::Return, HoldModifier::Ctrl));

        assert!(matches_hold_modifier(gdk::Key::Alt_L, HoldModifier::Alt));
        assert!(matches_hold_modifier(gdk::Key::Shift_R, HoldModifier::Shift));
        assert!(matches_hold_modifier(gdk::Key::Super_L, HoldModifier::Super));
        assert!(!matches_hold_modifier(gdk::Key::Control_L, HoldModifier::None));
    }

    #[test]
    fn checks_active_modifier_mask() {
        assert!(is_hold_modifier_active(
            gdk::ModifierType::CONTROL_MASK,
            HoldModifier::Ctrl
        ));
        assert!(!is_hold_modifier_active(
            gdk::ModifierType::empty(),
            HoldModifier::Ctrl
        ));
        assert!(is_hold_modifier_active(
            gdk::ModifierType::ALT_MASK,
            HoldModifier::Alt
        ));
        assert!(is_hold_modifier_active(
            gdk::ModifierType::empty(),
            HoldModifier::None
        ));
    }
}
