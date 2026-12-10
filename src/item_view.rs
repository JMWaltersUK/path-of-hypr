use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, CheckButton, Entry, GestureClick, Grid, Image, Label,
    Orientation, PolicyType, Revealer, RevealerTransitionType, ScrolledWindow, Separator, Stack,
    StackTransitionType, gdk, glib,
};
use tracing::warn;

use crate::clipboard::copy_text_to_clipboard;
use crate::config::RangeSettings;
use crate::parser::{AffixKind, AffixSlot, ItemRarity, ParsedAffix, ParsedItem};
use crate::ranges::prefill_bounds;
use crate::relative_time::{listing_age_label, unix_now};
use crate::trade::{
    AffixFilter, BaseSearchFilters, FloatBounds, NinjaCurrencyResult, NumericBounds,
    TradeSearchResult, trade_website_url,
};

const ITEM_ICON_MIN_HEIGHT: i32 = 96;
const ITEM_ICON_MIN_WIDTH: i32 = 72;
const ITEM_ICON_MAX_WIDTH: i32 = 200;
const CURRENCY_ICON_PIXEL_SIZE: i32 = 22;

struct AffixRowControl {
    kind: AffixKind,
    stat_template: String,
    check: CheckButton,
    min_entry: Entry,
    max_entry: Entry,
}

struct LevelFilterControl {
    check: CheckButton,
    min_entry: Entry,
    max_entry: Entry,
}

impl LevelFilterControl {
    fn collect_u32(&self) -> Option<NumericBounds> {
        if !self.check.is_active() {
            return None;
        }
        let bounds = NumericBounds {
            min: parse_opt_u32(&self.min_entry.text()),
            max: parse_opt_u32(&self.max_entry.text()),
        };
        if bounds.is_empty() {
            None
        } else {
            Some(bounds)
        }
    }

    fn collect_f64(&self) -> Option<FloatBounds> {
        if !self.check.is_active() {
            return None;
        }
        let bounds = FloatBounds {
            min: parse_opt_f64(&self.min_entry.text()),
            max: parse_opt_f64(&self.max_entry.text()),
        };
        if bounds.is_empty() {
            None
        } else {
            Some(bounds)
        }
    }
}

#[derive(Default)]
struct BasePropertyControls {
    match_base: Option<CheckButton>,
    corrupted: Option<CheckButton>,
    mirrored: Option<CheckButton>,
    unidentified: Option<CheckButton>,
    is_unique: bool,
    item_level: Option<LevelFilterControl>,
    required_level: Option<LevelFilterControl>,
    quality: Option<LevelFilterControl>,
    armour: Option<LevelFilterControl>,
    evasion: Option<LevelFilterControl>,
    energy_shield: Option<LevelFilterControl>,
    block_chance: Option<LevelFilterControl>,
    spirit: Option<LevelFilterControl>,
    physical_dps: Option<LevelFilterControl>,
    elemental_dps: Option<LevelFilterControl>,
    total_dps: Option<LevelFilterControl>,
    attacks_per_second: Option<LevelFilterControl>,
    crit_chance: Option<LevelFilterControl>,
    sockets: Option<LevelFilterControl>,
    gem_level: Option<LevelFilterControl>,
    waystone_tier: Option<LevelFilterControl>,
}

impl BasePropertyControls {
    fn collect(&self) -> BaseSearchFilters {
        let unidentified_checked = self
            .unidentified
            .as_ref()
            .is_some_and(|cb| cb.is_active());
        BaseSearchFilters {
            match_base: self
                .match_base
                .as_ref()
                .map(|cb| cb.is_active())
                .unwrap_or(true),
            non_unique_only: false,
            rarity_option: if unidentified_checked && self.is_unique {
                Some("unique")
            } else {
                None
            },
            corrupted: self
                .corrupted
                .as_ref()
                .filter(|cb| cb.is_active())
                .map(|_| true),
            mirrored: self
                .mirrored
                .as_ref()
                .filter(|cb| cb.is_active())
                .map(|_| true),
            identified: if unidentified_checked {
                Some(false)
            } else {
                None
            },
            item_level: self.item_level.as_ref().and_then(LevelFilterControl::collect_u32),
            required_level: self
                .required_level
                .as_ref()
                .and_then(LevelFilterControl::collect_u32),
            quality: self.quality.as_ref().and_then(LevelFilterControl::collect_u32),
            armour: self.armour.as_ref().and_then(LevelFilterControl::collect_u32),
            evasion: self.evasion.as_ref().and_then(LevelFilterControl::collect_u32),
            energy_shield: self
                .energy_shield
                .as_ref()
                .and_then(LevelFilterControl::collect_u32),
            block_chance: self
                .block_chance
                .as_ref()
                .and_then(LevelFilterControl::collect_u32),
            spirit: self.spirit.as_ref().and_then(LevelFilterControl::collect_u32),
            physical_dps: self
                .physical_dps
                .as_ref()
                .and_then(LevelFilterControl::collect_f64),
            elemental_dps: self
                .elemental_dps
                .as_ref()
                .and_then(LevelFilterControl::collect_f64),
            total_dps: self.total_dps.as_ref().and_then(LevelFilterControl::collect_f64),
            attacks_per_second: self
                .attacks_per_second
                .as_ref()
                .and_then(LevelFilterControl::collect_f64),
            crit_chance: self
                .crit_chance
                .as_ref()
                .and_then(LevelFilterControl::collect_f64),
            sockets: self.sockets.as_ref().and_then(LevelFilterControl::collect_u32),
            gem_level: self.gem_level.as_ref().and_then(LevelFilterControl::collect_u32),
            waystone_tier: self
                .waystone_tier
                .as_ref()
                .and_then(LevelFilterControl::collect_u32),
        }
    }
}

struct CurrencyState {
    want_id: String,
    display_name: String,
    stack_size: u32,
}

pub struct ItemView {
    root: Grid,
    icon_frame: GtkBox,
    icon_image: Image,
    icon_placeholder: Label,
    item_meta_box: GtkBox,
    base_props_box: GtkBox,
    ninja_ref_label: Label,
    base_controls: Rc<RefCell<BasePropertyControls>>,
    range_settings: Rc<Cell<RangeSettings>>,
    currency_state: Rc<RefCell<Option<CurrencyState>>>,
    affixes_box: GtkBox,
    affix_rows: Rc<RefCell<Vec<AffixRowControl>>>,
    current_item: Rc<RefCell<Option<ParsedItem>>>,
    status_label: Label,
    price_summary_label: Label,
    results_stack: Stack,
    results_box: GtkBox,
    results_scroll: ScrolledWindow,
    open_web_btn: Button,
    last_web_url: Rc<RefCell<Option<String>>>,
}

impl ItemView {
    pub fn new(
        initial_range_settings: RangeSettings,
        on_search: Rc<dyn Fn(ParsedItem, Vec<AffixFilter>, BaseSearchFilters)>,
        on_currency_lookup: Rc<dyn Fn(String, String, u32, bool)>,
    ) -> Self {
        // 60/40 horizontal split via a 5-column homogeneous grid (3 cols item, 2 cols results).
        let root = Grid::builder()
            .column_homogeneous(true)
            .column_spacing(12)
            .hexpand(true)
            .vexpand(true)
            .build();

        // Left column (60%): item image + name/level header, base properties, grouped affixes, Search button.
        let left_col = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .vexpand(true)
            .build();
        left_col.add_css_class("poe2-item-left-col");

        let top_section = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(8)
            .build();
        top_section.add_css_class("poe2-item-top-section");

        let item_header_box = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(12)
            .build();

        let icon_frame = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .halign(Align::Start)
            .valign(Align::Center)
            .width_request(ITEM_ICON_MIN_HEIGHT)
            .height_request(ITEM_ICON_MIN_HEIGHT)
            .hexpand(false)
            .vexpand(false)
            .build();
        icon_frame.add_css_class("poe2-item-icon-frame");

        // Image::pixel_size is dynamically synced to item_meta_box's exact height so the icon never stretches the header.
        let icon_image = Image::builder()
            .pixel_size(ITEM_ICON_MIN_HEIGHT - 10)
            .halign(Align::Center)
            .valign(Align::Center)
            .hexpand(true)
            .vexpand(true)
            .visible(false)
            .build();

        let icon_placeholder = Label::builder()
            .label("No Image")
            .halign(Align::Center)
            .valign(Align::Center)
            .vexpand(true)
            .build();
        icon_placeholder.add_css_class("poe2-item-icon-placeholder");

        icon_frame.append(&icon_image);
        icon_frame.append(&icon_placeholder);

        let item_meta_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(6)
            .hexpand(true)
            .valign(Align::Center)
            .build();

        item_header_box.append(&icon_frame);
        item_header_box.append(&item_meta_box);

        let base_props_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(4)
            .visible(false)
            .build();

        let ninja_ref_label = Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .build();
        ninja_ref_label.add_css_class("poe2-ninja-ref-banner");

        top_section.append(&item_header_box);
        top_section.append(&base_props_box);
        top_section.append(&ninja_ref_label);

        let affixes_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(5)
            .build();

        let affixes_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&affixes_box)
            .build();

        let search_btn = Button::with_label("Search");
        search_btn.add_css_class("poe2-btn-primary");
        search_btn.set_hexpand(true);

        left_col.append(&top_section);
        left_col.append(&affixes_scroll);
        left_col.append(&search_btn);

        // Right column (40%): match summary + scrollable search results list + Open in website button.
        let right_col = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .vexpand(true)
            .build();

        let status_label = Label::builder()
            .xalign(0.0)
            .wrap(true)
            .lines(3)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .visible(false)
            .build();
        status_label.add_css_class("poe2-overlay-hint");

        let price_summary_label = Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .build();
        price_summary_label.add_css_class("poe2-summary-banner");

        let placeholder_label = Label::builder()
            .label("Search to populate results")
            .halign(Align::Center)
            .valign(Align::Center)
            .hexpand(true)
            .vexpand(true)
            .wrap(true)
            .build();
        placeholder_label.add_css_class("poe2-results-placeholder");

        let results_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(4)
            .build();

        let results_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&results_box)
            .build();

        let results_stack = Stack::builder()
            .transition_type(StackTransitionType::None)
            .vexpand(true)
            .hexpand(true)
            .build();
        results_stack.add_named(&placeholder_label, Some("placeholder"));
        results_stack.add_named(&results_scroll, Some("list"));
        results_stack.set_visible_child_name("placeholder");

        let open_web_btn = Button::with_label("Open in website");
        open_web_btn.add_css_class("poe2-btn-secondary");
        open_web_btn.set_hexpand(true);
        open_web_btn.set_sensitive(false);

        right_col.append(&status_label);
        right_col.append(&price_summary_label);
        right_col.append(&results_stack);
        right_col.append(&open_web_btn);

        root.attach(&left_col, 0, 0, 3, 1);
        root.attach(&right_col, 3, 0, 2, 1);

        let base_controls: Rc<RefCell<BasePropertyControls>> =
            Rc::new(RefCell::new(BasePropertyControls::default()));
        let range_settings = Rc::new(Cell::new(initial_range_settings));
        let currency_state: Rc<RefCell<Option<CurrencyState>>> = Rc::new(RefCell::new(None));
        let affix_rows: Rc<RefCell<Vec<AffixRowControl>>> = Rc::new(RefCell::new(Vec::new()));
        let current_item: Rc<RefCell<Option<ParsedItem>>> = Rc::new(RefCell::new(None));
        let last_web_url: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

        let url_for_open = Rc::clone(&last_web_url);
        open_web_btn.connect_clicked(move |_| {
            let Some(url) = url_for_open.borrow().clone() else {
                return;
            };
            if let Err(err) = Command::new("xdg-open").arg(&url).spawn() {
                warn!(error = %err, url = %url, "failed to open trade website via xdg-open");
            }
        });

        let item_for_search = Rc::clone(&current_item);
        let rows_for_search = Rc::clone(&affix_rows);
        let base_for_search = Rc::clone(&base_controls);
        let currency_for_search = Rc::clone(&currency_state);
        search_btn.connect_clicked(move |_| {
            if let Some(curr) = currency_for_search.borrow().as_ref() {
                on_currency_lookup(
                    curr.want_id.clone(),
                    curr.display_name.clone(),
                    curr.stack_size,
                    true,
                );
                return;
            }
            let Some(item) = item_for_search.borrow().clone() else {
                return;
            };
            let filters = collect_checked_filters(&rows_for_search.borrow());
            let base_filters = base_for_search.borrow().collect();
            on_search(item, filters, base_filters);
        });

        Self {
            root,
            icon_frame,
            icon_image,
            icon_placeholder,
            item_meta_box,
            base_props_box,
            ninja_ref_label,
            base_controls,
            range_settings,
            currency_state,
            affixes_box,
            affix_rows,
            current_item,
            status_label,
            price_summary_label,
            results_stack,
            results_box,
            results_scroll,
            open_web_btn,
            last_web_url,
        }
    }

    pub fn set_range_settings(&self, settings: RangeSettings) {
        self.range_settings.set(settings);
    }

    pub fn set_ninja_reference(&self, text: &str) {
        self.ninja_ref_label.set_text(text);
        self.ninja_ref_label.set_visible(true);
    }

    pub fn widget(&self) -> &Grid {
        &self.root
    }

    pub fn load_currency_item(&self, item: ParsedItem, want_id: String) {
        self.clear_icon();
        self.clear_results();
        self.price_summary_label.set_visible(false);
        self.ninja_ref_label.set_visible(false);
        *self.last_web_url.borrow_mut() = None;
        self.open_web_btn.set_sensitive(false);
        clear_box(&self.item_meta_box);
        clear_box(&self.base_props_box);
        self.base_props_box.set_visible(false);
        clear_box(&self.affixes_box);
        *self.affix_rows.borrow_mut() = Vec::new();
        *self.base_controls.borrow_mut() = BasePropertyControls::default();

        let primary_name = item
            .name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or(&item.base_type)
            .to_string();
        let name_label = Label::builder()
            .label(&primary_name)
            .xalign(0.0)
            .wrap(true)
            .build();
        name_label.add_css_class("poe2-item-meta-name");
        self.item_meta_box.append(&name_label);

        let stack_size = item.stack_size.unwrap_or(1).max(1);
        if stack_size > 1 {
            let stack_label = Label::builder()
                .label(&format!("Stack: {stack_size}"))
                .xalign(0.0)
                .build();
            stack_label.add_css_class("poe2-item-meta-base");
            self.item_meta_box.append(&stack_label);
        }

        let hint = Label::builder()
            .label("Live poe.ninja Currency Exchange rates (cached 15m). Click Search to refresh.")
            .xalign(0.0)
            .wrap(true)
            .margin_top(6)
            .build();
        hint.add_css_class("poe2-overlay-hint");
        self.affixes_box.append(&hint);

        *self.currency_state.borrow_mut() = Some(CurrencyState {
            want_id,
            display_name: primary_name,
            stack_size,
        });
        *self.current_item.borrow_mut() = Some(item);
        self.sync_icon_frame_size(None);
        self.set_status("Fetching poe.ninja market prices...", false);
    }

    pub fn load_item(&self, item: ParsedItem) {
        *self.currency_state.borrow_mut() = None;
        self.clear_icon();
        self.clear_results();
        self.price_summary_label.set_visible(false);
        self.ninja_ref_label.set_visible(false);
        *self.last_web_url.borrow_mut() = None;
        self.open_web_btn.set_sensitive(false);
        clear_box(&self.item_meta_box);
        clear_box(&self.base_props_box);
        self.base_props_box.set_visible(false);
        clear_box(&self.affixes_box);

        // Populate item name/base and configurable Item Level / Required Level next to icon.
        let primary_name = item
            .name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or(&item.base_type);
        let name_label = Label::builder()
            .label(primary_name)
            .xalign(0.0)
            .wrap(true)
            .build();
        name_label.add_css_class("poe2-item-meta-name");
        self.item_meta_box.append(&name_label);

        if item
            .name
            .as_deref()
            .is_some_and(|n| !n.is_empty() && n != item.base_type)
            && !item.base_type.is_empty()
        {
            let base_label = Label::builder()
                .label(&item.base_type)
                .xalign(0.0)
                .wrap(true)
                .build();
            base_label.add_css_class("poe2-item-meta-base");
            self.item_meta_box.append(&base_label);
        }

        let mut controls = BasePropertyControls {
            is_unique: item.rarity == ItemRarity::Unique,
            ..BasePropertyControls::default()
        };

        if !item.base_type.is_empty() {
            let match_base_check =
                CheckButton::with_label(&format!("Match Base ({})", item.base_type));
            match_base_check.set_active(matches!(
                item.rarity,
                ItemRarity::Unique | ItemRarity::Gem
            ));
            match_base_check.add_css_class("poe2-affix-label");
            self.item_meta_box.append(&match_base_check);
            controls.match_base = Some(match_base_check);
        }

        if item.corrupted || item.mirrored || item.unidentified {
            let flags_row = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(10)
                .build();
            if item.corrupted {
                let cb = CheckButton::with_label("Corrupted");
                cb.set_active(false);
                cb.add_css_class("poe2-affix-label");
                flags_row.append(&cb);
                controls.corrupted = Some(cb);
            }
            if item.mirrored {
                let cb = CheckButton::with_label("Mirrored");
                cb.set_active(false);
                cb.add_css_class("poe2-affix-label");
                flags_row.append(&cb);
                controls.mirrored = Some(cb);
            }
            if item.unidentified {
                let cb = CheckButton::with_label("Unidentified");
                cb.set_active(item.rarity == ItemRarity::Unique);
                cb.add_css_class("poe2-affix-label");
                flags_row.append(&cb);
                controls.unidentified = Some(cb);
            }
            self.item_meta_box.append(&flags_row);
        }

        controls.item_level = item.item_level.map(|ilvl| {
            let (row, ctrl) = build_numeric_row("Item Level", &ilvl.to_string());
            self.item_meta_box.append(&row);
            ctrl
        });

        controls.required_level = item.required_level.map(|req_lvl| {
            let (row, ctrl) = build_numeric_row("Req. Level", &req_lvl.to_string());
            self.item_meta_box.append(&row);
            ctrl
        });

        // Base item properties in a compact 2-column grid above the affix sections.
        let props_grid = Grid::builder()
            .column_homogeneous(true)
            .column_spacing(6)
            .row_spacing(5)
            .hexpand(true)
            .build();
        let mut prop_idx = 0i32;

        let props = &item.properties;
        controls.armour = props
            .armour
            .map(|v| attach_prop_cell(&props_grid, &mut prop_idx, "Armour", &v.to_string()));
        controls.evasion = props
            .evasion
            .map(|v| attach_prop_cell(&props_grid, &mut prop_idx, "Evasion", &v.to_string()));
        controls.energy_shield = props.energy_shield.map(|v| {
            attach_prop_cell(&props_grid, &mut prop_idx, "Energy Shield", &v.to_string())
        });
        controls.block_chance = props
            .block_chance
            .map(|v| attach_prop_cell(&props_grid, &mut prop_idx, "Block %", &v.to_string()));
        controls.spirit = props
            .spirit
            .map(|v| attach_prop_cell(&props_grid, &mut prop_idx, "Spirit", &v.to_string()));
        controls.total_dps = props.total_dps.map(|v| {
            attach_prop_cell(&props_grid, &mut prop_idx, "Total DPS", &format_number(v))
        });
        controls.physical_dps = props.physical_dps.map(|v| {
            attach_prop_cell(&props_grid, &mut prop_idx, "Phys DPS", &format_number(v))
        });
        controls.elemental_dps = props.elemental_dps.map(|v| {
            attach_prop_cell(&props_grid, &mut prop_idx, "Ele DPS", &format_number(v))
        });
        controls.attacks_per_second = props.attacks_per_second.map(|v| {
            attach_prop_cell(&props_grid, &mut prop_idx, "APS", &format_number(v))
        });
        controls.crit_chance = props.crit_chance.map(|v| {
            attach_prop_cell(&props_grid, &mut prop_idx, "Crit %", &format_number(v))
        });
        controls.sockets = props
            .sockets
            .map(|v| attach_prop_cell(&props_grid, &mut prop_idx, "Sockets", &v.to_string()));
        controls.quality = props
            .quality
            .map(|v| attach_prop_cell(&props_grid, &mut prop_idx, "Quality %", &v.to_string()));
        controls.gem_level = props
            .gem_level
            .map(|v| attach_prop_cell(&props_grid, &mut prop_idx, "Gem Lvl", &v.to_string()));
        controls.waystone_tier = props.waystone_tier.map(|v| {
            attach_prop_cell(&props_grid, &mut prop_idx, "Tier", &v.to_string())
        });

        if prop_idx > 0 {
            self.base_props_box.append(&props_grid);
            self.base_props_box.set_visible(true);
        }

        *self.base_controls.borrow_mut() = controls;
        self.sync_icon_frame_size(None);

        // Group affixes into visibly separated sections with centered titles.
        let sections: [(&str, AffixSlot); 7] = [
            ("Totals", AffixSlot::Pseudo),
            ("Implicits", AffixSlot::Implicit),
            ("Enchants", AffixSlot::Enchant),
            ("Runes", AffixSlot::Rune),
            ("Prefixes", AffixSlot::Prefix),
            ("Suffixes", AffixSlot::Suffix),
            ("Modifiers", AffixSlot::Other),
        ];

        let active_range = self.range_settings.get();
        let mut rows = Vec::with_capacity(item.affixes.len());
        for (title, slot) in sections {
            let group: Vec<&ParsedAffix> = item
                .affixes
                .iter()
                .filter(|affix| affix.slot == slot)
                .collect();
            if group.is_empty() {
                continue;
            }

            self.affixes_box.append(&build_section_divider(title));
            for affix in group {
                let (row_box, control) = build_affix_row(affix, active_range);
                self.affixes_box.append(&row_box);
                rows.push(control);
            }
        }

        if rows.is_empty() {
            let empty = Label::builder()
                .label("No rollable affixes parsed; search matches base item.")
                .xalign(0.0)
                .wrap(true)
                .build();
            empty.add_css_class("poe2-overlay-hint");
            self.affixes_box.append(&empty);
        }

        *self.affix_rows.borrow_mut() = rows;
        *self.current_item.borrow_mut() = Some(item);
        self.status_label.set_visible(false);
        self.results_stack.set_visible_child_name("placeholder");
    }

    pub fn set_icon_bytes(&self, bytes: &[u8]) {
        let gbytes = glib::Bytes::from(bytes);
        if let Ok(texture) = gdk::Texture::from_bytes(&gbytes) {
            let aspect = if texture.height() > 0 {
                Some(texture.width() as f64 / texture.height() as f64)
            } else {
                None
            };
            self.sync_icon_frame_size(aspect);
            self.icon_image.set_paintable(Some(&texture));
            self.icon_image.set_visible(true);
            self.icon_placeholder.set_visible(false);
        }
    }

    fn sync_icon_frame_size(&self, texture_aspect: Option<f64>) {
        let (_, natural_h, _, _) = self.item_meta_box.measure(Orientation::Vertical, -1);
        let target_h = natural_h.max(ITEM_ICON_MIN_HEIGHT);
        let inner_h = (target_h - 10).max(48);
        let (target_w, pixel_size) = match texture_aspect {
            Some(aspect) if aspect > 0.0 => {
                let desired_w = ((inner_h as f64) * aspect)
                    .round()
                    .clamp(ITEM_ICON_MIN_WIDTH as f64, ITEM_ICON_MAX_WIDTH as f64)
                    as i32;
                let frame_w = (desired_w + 10).clamp(ITEM_ICON_MIN_WIDTH, ITEM_ICON_MAX_WIDTH);
                // Image::pixel_size bounds the longest side; using max(inner_h, desired_w) fills target_h exactly.
                (frame_w, inner_h.max(desired_w))
            }
            _ => (
                target_h.clamp(ITEM_ICON_MIN_WIDTH, ITEM_ICON_MIN_HEIGHT + 32),
                inner_h,
            ),
        };
        self.icon_frame.set_height_request(target_h);
        self.icon_frame.set_width_request(target_w);
        self.icon_image.set_pixel_size(pixel_size);
    }

    pub fn clear_icon(&self) {
        self.icon_image.set_paintable(Option::<&gdk::Texture>::None);
        self.icon_image.set_visible(false);
        self.icon_placeholder.set_visible(true);
    }

    pub fn set_status(&self, message: &str, is_error: bool) {
        self.status_label.remove_css_class("poe2-overlay-hint");
        self.status_label.remove_css_class("poe2-settings-status-err");
        if is_error {
            self.status_label.add_css_class("poe2-settings-status-err");
        } else {
            self.status_label.add_css_class("poe2-overlay-hint");
        }
        self.status_label.set_text(message);
        self.status_label.set_visible(true);
    }

    pub fn show_results(
        &self,
        result: &TradeSearchResult,
        currency_icons: &HashMap<String, Vec<u8>>,
        price_summary: Option<&str>,
    ) {
        self.clear_results();
        self.results_stack.set_visible_child_name("list");
        self.results_scroll.vadjustment().set_value(0.0);

        if let Some(summary_text) = price_summary {
            self.price_summary_label.set_text(summary_text);
            self.price_summary_label.set_visible(true);
        } else {
            self.price_summary_label.set_visible(false);
        }

        if !result.query_id.is_empty() && !result.league.is_empty() {
            let url = trade_website_url(&result.league, &result.query_id);
            *self.last_web_url.borrow_mut() = Some(url);
            self.open_web_btn.set_sensitive(true);
        } else {
            *self.last_web_url.borrow_mut() = None;
            self.open_web_btn.set_sensitive(false);
        }

        let mut summary = format!(
            "{} matches in {} (showing {})",
            result.total,
            result.league,
            result.listings.len()
        );
        if result.unmatched_filters > 0 {
            summary.push_str(&format!(
                " - {} stat(s) unmatched",
                result.unmatched_filters
            ));
        }
        self.set_status(&summary, false);

        if result.listings.is_empty() {
            let empty = Label::builder()
                .label("No matching listings found.")
                .xalign(0.0)
                .build();
            empty.add_css_class("poe2-overlay-hint");
            self.results_box.append(&empty);
            return;
        }

        let mut decoded_icons: HashMap<String, gdk::Texture> = HashMap::new();
        for (currency_id, bytes) in currency_icons {
            let gbytes = glib::Bytes::from(bytes.as_slice());
            if let Ok(texture) = gdk::Texture::from_bytes(&gbytes) {
                decoded_icons.insert(currency_id.clone(), texture);
            }
        }

        let now_unix = unix_now();
        for listing in &result.listings {
            let card = GtkBox::builder()
                .orientation(Orientation::Vertical)
                .spacing(0)
                .build();
            card.add_css_class("poe2-listing-row");

            let row = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(10)
                .build();

            let price_box = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(5)
                .valign(Align::Center)
                .width_request(76)
                .build();

            let currency_key = listing.price_currency.to_ascii_lowercase();
            if let Some(texture) = decoded_icons.get(&currency_key) {
                let currency_img = Image::builder()
                    .pixel_size(CURRENCY_ICON_PIXEL_SIZE)
                    .tooltip_text(&listing.price_currency)
                    .valign(Align::Center)
                    .build();
                currency_img.set_paintable(Some(texture));

                let amount_label = Label::builder()
                    .label(&format_number(listing.price_amount))
                    .xalign(0.0)
                    .build();
                amount_label.add_css_class("poe2-listing-price");

                price_box.append(&currency_img);
                price_box.append(&amount_label);
            } else {
                let fallback_label = Label::builder()
                    .label(&format!(
                        "{} {}",
                        format_number(listing.price_amount),
                        listing.price_currency
                    ))
                    .xalign(0.0)
                    .build();
                fallback_label.add_css_class("poe2-listing-price");
                price_box.append(&fallback_label);
            }

            let info_col = GtkBox::builder()
                .orientation(Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();

            let name_label = Label::builder()
                .label(&listing.item_name)
                .xalign(0.0)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            name_label.add_css_class("poe2-listing-name");

            let ilvl_text = listing
                .ilvl
                .map(|v| format!("iLvl {v} | "))
                .unwrap_or_default();
            let meta_label = Label::builder()
                .label(&format!("{ilvl_text}@{}", listing.seller))
                .xalign(0.0)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            meta_label.add_css_class("poe2-listing-meta");

            info_col.append(&name_label);
            info_col.append(&meta_label);

            let badge_col = GtkBox::builder()
                .orientation(Orientation::Vertical)
                .spacing(2)
                .halign(Align::End)
                .valign(Align::Center)
                .build();

            let trade_badge = Label::builder()
                .label(if listing.instant_buyout {
                    "Instant"
                } else {
                    "In-Person"
                })
                .halign(Align::End)
                .build();
            trade_badge.add_css_class(if listing.instant_buyout {
                "poe2-badge-instant"
            } else {
                "poe2-badge-in-person"
            });
            badge_col.append(&trade_badge);

            if let Some(age) = listing_age_label(&listing.indexed, now_unix) {
                let age_label = Label::builder()
                    .label(&age)
                    .halign(Align::End)
                    .build();
                age_label.add_css_class("poe2-listing-age");
                badge_col.append(&age_label);
            }

            row.append(&price_box);
            row.append(&info_col);
            row.append(&badge_col);
            card.append(&row);

            let has_whisper = !listing.instant_buyout && listing.whisper.is_some();
            if !listing.mods.is_empty() || has_whisper {
                let details_box = GtkBox::builder()
                    .orientation(Orientation::Vertical)
                    .spacing(3)
                    .build();
                details_box.add_css_class("poe2-listing-mods-box");

                for mod_line in &listing.mods {
                    let mod_label = Label::builder()
                        .label(mod_line)
                        .xalign(0.0)
                        .wrap(true)
                        .build();
                    mod_label.add_css_class("poe2-listing-mod-line");
                    details_box.append(&mod_label);
                }

                if has_whisper && let Some(whisper_text) = listing.whisper.clone() {
                    let whisper_btn = Button::with_label("Copy Whisper");
                    whisper_btn.add_css_class("poe2-whisper-btn");
                    whisper_btn.set_halign(Align::Start);
                    whisper_btn.set_margin_top(4);
                    whisper_btn.connect_clicked(move |btn| {
                        match copy_text_to_clipboard(&whisper_text) {
                            Ok(()) => btn.set_label("Whisper Copied!"),
                            Err(err) => {
                                warn!(error = %err, "failed to copy trade whisper to clipboard");
                                btn.set_label("Copy Failed");
                            }
                        }
                    });
                    details_box.append(&whisper_btn);
                }

                let revealer = Revealer::builder()
                    .transition_type(RevealerTransitionType::SlideDown)
                    .transition_duration(120)
                    .reveal_child(false)
                    .child(&details_box)
                    .build();
                card.append(&revealer);

                let click = GestureClick::new();
                let revealer_toggle = revealer.clone();
                click.connect_released(move |_, _, _, _| {
                    revealer_toggle.set_reveal_child(!revealer_toggle.reveals_child());
                });
                row.add_controller(click);
            }

            self.results_box.append(&card);
        }
    }

    pub fn show_ninja_currency_results(
        &self,
        result: &NinjaCurrencyResult,
        stack_size: u32,
        currency_icons: &HashMap<String, Vec<u8>>,
    ) {
        self.clear_results();
        self.results_stack.set_visible_child_name("list");
        self.results_scroll.vadjustment().set_value(0.0);

        if !result.web_url.is_empty() {
            *self.last_web_url.borrow_mut() = Some(result.web_url.clone());
            self.open_web_btn.set_sensitive(true);
        } else {
            *self.last_web_url.borrow_mut() = None;
            self.open_web_btn.set_sensitive(false);
        }

        let mut summary_parts = vec![format!("poe.ninja ({})", result.league)];
        if let Some(change) = result.change_7d_pct {
            let sign = if change >= 0.0 { "+" } else { "" };
            summary_parts.push(format!("7d: {sign}{change:.1}%"));
        }
        if let Some(vol) = result.volume_primary {
            summary_parts.push(format!(
                "24h Vol: {} {}",
                format_price_value(vol),
                result.primary_currency
            ));
        }
        self.set_status(&summary_parts.join(" | "), false);

        if result.quotes.is_empty() {
            let empty = Label::builder()
                .label("No live poe.ninja market quotes available for this item.")
                .xalign(0.0)
                .wrap(true)
                .build();
            empty.add_css_class("poe2-overlay-hint");
            self.results_box.append(&empty);
            return;
        }

        let mut decoded_icons: HashMap<String, gdk::Texture> = HashMap::new();
        for (currency_id, bytes) in currency_icons {
            let gbytes = glib::Bytes::from(bytes.as_slice());
            if let Ok(texture) = gdk::Texture::from_bytes(&gbytes) {
                decoded_icons.insert(currency_id.clone(), texture);
            }
        }

        for quote in &result.quotes {
            let row = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(10)
                .build();
            row.add_css_class("poe2-listing-row");

            let price_box = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(6)
                .valign(Align::Center)
                .width_request(110)
                .build();

            let currency_key = quote.currency_id.to_ascii_lowercase();
            if let Some(texture) = decoded_icons.get(&currency_key) {
                let currency_img = Image::builder()
                    .pixel_size(CURRENCY_ICON_PIXEL_SIZE)
                    .tooltip_text(&quote.currency_name)
                    .valign(Align::Center)
                    .build();
                currency_img.set_paintable(Some(texture));

                let amount_label = Label::builder()
                    .label(&format_price_value(quote.unit_value))
                    .xalign(0.0)
                    .build();
                amount_label.add_css_class("poe2-listing-price");

                price_box.append(&currency_img);
                price_box.append(&amount_label);
            } else {
                let fallback_label = Label::builder()
                    .label(&format!(
                        "{} {}",
                        format_price_value(quote.unit_value),
                        quote.currency_id
                    ))
                    .xalign(0.0)
                    .build();
                fallback_label.add_css_class("poe2-listing-price");
                price_box.append(&fallback_label);
            }

            let info_col = GtkBox::builder()
                .orientation(Orientation::Vertical)
                .spacing(2)
                .hexpand(true)
                .build();

            let unit_label = Label::builder()
                .label(&format!("1 {} = {} {}", result.item_name, format_price_value(quote.unit_value), quote.currency_name))
                .xalign(0.0)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            unit_label.add_css_class("poe2-listing-name");
            info_col.append(&unit_label);

            if stack_size > 1 {
                let stack_total = quote.unit_value * stack_size as f64;
                let stack_label = Label::builder()
                    .label(&format!(
                        "Stack ({stack_size}): {} {}",
                        format_price_value(stack_total),
                        quote.currency_name
                    ))
                    .xalign(0.0)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                stack_label.add_css_class("poe2-listing-meta");
                info_col.append(&stack_label);
            }

            row.append(&price_box);
            row.append(&info_col);
            self.results_box.append(&row);
        }
    }

    pub fn clear_results(&self) {
        clear_box(&self.results_box);
    }
}

fn attach_prop_cell(
    grid: &Grid,
    idx: &mut i32,
    label_text: &str,
    default_value: &str,
) -> LevelFilterControl {
    let (row, ctrl) = build_numeric_row_compact(label_text, default_value);
    let col = *idx % 2;
    let grid_row = *idx / 2;
    grid.attach(&row, col, grid_row, 1, 1);
    *idx += 1;
    ctrl
}

fn build_numeric_row_compact(label_text: &str, default_value: &str) -> (GtkBox, LevelFilterControl) {
    let row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(5)
        .hexpand(true)
        .build();
    row.add_css_class("poe2-affix-row");

    let check = CheckButton::new();
    check.set_active(false);

    let label = Label::builder()
        .label(label_text)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    label.add_css_class("poe2-affix-label");

    let min_entry = Entry::builder()
        .placeholder_text("min")
        .text(default_value)
        .width_chars(3)
        .max_width_chars(5)
        .build();
    min_entry.add_css_class("poe2-bound-entry");
    min_entry.add_css_class("poe2-bound-entry-compact");

    let max_entry = Entry::builder()
        .placeholder_text("max")
        .width_chars(3)
        .max_width_chars(5)
        .build();
    max_entry.add_css_class("poe2-bound-entry");
    max_entry.add_css_class("poe2-bound-entry-compact");

    row.append(&check);
    row.append(&label);
    row.append(&min_entry);
    row.append(&max_entry);

    (
        row,
        LevelFilterControl {
            check,
            min_entry,
            max_entry,
        },
    )
}

fn build_numeric_row(label_text: &str, default_value: &str) -> (GtkBox, LevelFilterControl) {
    let row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    row.add_css_class("poe2-affix-row");

    let check = CheckButton::new();
    check.set_active(false);

    let label = Label::builder()
        .label(label_text)
        .xalign(0.0)
        .hexpand(true)
        .build();
    label.add_css_class("poe2-affix-label");

    let min_entry = Entry::builder()
        .placeholder_text("min")
        .text(default_value)
        .width_chars(4)
        .max_width_chars(6)
        .build();
    min_entry.add_css_class("poe2-bound-entry");

    let max_entry = Entry::builder()
        .placeholder_text("max")
        .width_chars(4)
        .max_width_chars(6)
        .build();
    max_entry.add_css_class("poe2-bound-entry");

    row.append(&check);
    row.append(&label);
    row.append(&min_entry);
    row.append(&max_entry);

    (
        row,
        LevelFilterControl {
            check,
            min_entry,
            max_entry,
        },
    )
}

fn build_section_divider(title: &str) -> GtkBox {
    let row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .margin_top(4)
        .margin_bottom(2)
        .build();

    let left_line = Separator::new(Orientation::Horizontal);
    left_line.set_hexpand(true);
    left_line.set_valign(Align::Center);
    left_line.add_css_class("poe2-section-divider-line");

    let label = Label::builder()
        .label(title)
        .valign(Align::Center)
        .build();
    label.add_css_class("poe2-section-divider-label");

    let right_line = Separator::new(Orientation::Horizontal);
    right_line.set_hexpand(true);
    right_line.set_valign(Align::Center);
    right_line.add_css_class("poe2-section-divider-line");

    row.append(&left_line);
    row.append(&label);
    row.append(&right_line);
    row
}

fn build_affix_row(affix: &ParsedAffix, range_settings: RangeSettings) -> (GtkBox, AffixRowControl) {
    let row_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    row_box.add_css_class("poe2-affix-row");

    let check = CheckButton::new();
    check.set_active(false);
    row_box.append(&check);

    if let Some(tier) = affix.tier {
        let badge = Label::builder().label(&format!("T{tier}")).build();
        badge.add_css_class("poe2-tier-badge");
        row_box.append(&badge);
    }

    let text_label = Label::builder()
        .label(&affix.display_text)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    text_label.add_css_class("poe2-affix-label");

    let (prefill_min, prefill_max) =
        prefill_bounds(affix, range_settings.mode, range_settings.percent);

    let min_entry = Entry::builder()
        .placeholder_text("min")
        .width_chars(4)
        .max_width_chars(6)
        .build();
    min_entry.add_css_class("poe2-bound-entry");
    if let Some(min_val) = prefill_min {
        min_entry.set_text(&format_number(min_val));
    }

    let max_entry = Entry::builder()
        .placeholder_text("max")
        .width_chars(4)
        .max_width_chars(6)
        .build();
    max_entry.add_css_class("poe2-bound-entry");
    if let Some(max_val) = prefill_max {
        max_entry.set_text(&format_number(max_val));
    }

    row_box.append(&text_label);
    row_box.append(&min_entry);
    row_box.append(&max_entry);

    (
        row_box,
        AffixRowControl {
            kind: affix.kind,
            stat_template: affix.stat_template.clone(),
            check,
            min_entry,
            max_entry,
        },
    )
}

fn collect_checked_filters(rows: &[AffixRowControl]) -> Vec<AffixFilter> {
    rows.iter()
        .filter(|row| row.check.is_active())
        .map(|row| AffixFilter {
            kind: row.kind,
            stat_template: row.stat_template.clone(),
            min: parse_opt_f64(&row.min_entry.text()),
            max: parse_opt_f64(&row.max_entry.text()),
        })
        .collect()
}

fn parse_opt_f64(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

fn parse_opt_u32(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<u32>().ok()
}

fn format_price_value(value: f64) -> String {
    if value >= 100.0 {
        format!("{}", value.round() as i64)
    } else if value >= 1.0 {
        format_number(value)
    } else if value >= 0.01 {
        format!("{value:.3}")
    } else {
        format!("{value:.4}")
    }
}

fn format_number(value: f64) -> String {
    if (value.fract()).abs() < 1e-6 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.2}")
    }
}

fn clear_box(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
