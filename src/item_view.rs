use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, CheckButton, DropDown, Entry, Grid, Image, Label, Orientation,
    PolicyType, ScrolledWindow, Separator, SizeGroup, SizeGroupMode, Stack, StackTransitionType,
    ToggleButton, gdk, glib,
};
use tracing::warn;

use crate::parser::{AffixKind, AffixSlot, ItemRarity, ParsedAffix, ParsedItem};
use crate::trade::{
    AffixFilter, BaseSearchFilters, ExchangeSearchResult, FloatBounds, NumericBounds,
    TradeSearchResult, exchange_website_url, trade_website_url,
};

const ITEM_ICON_MIN_HEIGHT: i32 = 96;
const ITEM_ICON_MIN_WIDTH: i32 = 72;
const ITEM_ICON_MAX_WIDTH: i32 = 200;
const CURRENCY_ICON_PIXEL_SIZE: i32 = 22;

const QUOTE_CURRENCIES: [(&str, &str); 3] = [
    ("exalted", "Exalted Orb"),
    ("divine", "Divine Orb"),
    ("chaos", "Chaos Orb"),
];

pub fn default_quote_currency(want_id: &str) -> &'static str {
    if want_id.eq_ignore_ascii_case("exalted") {
        "divine"
    } else {
        "exalted"
    }
}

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
        BaseSearchFilters {
            match_base: self
                .match_base
                .as_ref()
                .map(|cb| cb.is_active())
                .unwrap_or(true),
            non_unique_only: false,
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
    stack_size: u32,
    quote_dropdown: DropDown,
}

pub struct ItemView {
    root: GtkBox,
    icon_frame: GtkBox,
    icon_image: Image,
    icon_placeholder: Label,
    item_meta_box: GtkBox,
    base_props_box: GtkBox,
    base_controls: Rc<RefCell<BasePropertyControls>>,
    currency_state: Rc<RefCell<Option<CurrencyState>>>,
    on_exchange_search: Rc<dyn Fn(String, String, u32)>,
    affixes_box: GtkBox,
    affix_rows: Rc<RefCell<Vec<AffixRowControl>>>,
    current_item: Rc<RefCell<Option<ParsedItem>>>,
    status_label: Label,
    results_stack: Stack,
    results_box: GtkBox,
    results_scroll: ScrolledWindow,
    open_web_btn: Button,
    last_web_url: Rc<RefCell<Option<String>>>,
}

impl ItemView {
    pub fn new(
        on_search: Rc<dyn Fn(ParsedItem, Vec<AffixFilter>, BaseSearchFilters)>,
        on_exchange_search: Rc<dyn Fn(String, String, u32)>,
    ) -> Self {
        // Two equal 50/50 columns separated by a crisp 1px vertical divider.
        let root = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(12)
            .vexpand(true)
            .build();

        let column_size_group = SizeGroup::new(SizeGroupMode::Horizontal);

        // Left column (50%): item image + name/level header, separator, grouped affixes, Search button.
        let left_col = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .vexpand(true)
            .build();
        column_size_group.add_widget(&left_col);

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

        top_section.append(&item_header_box);
        top_section.append(&base_props_box);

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

        // Right column (50%): match summary + scrollable search results list + Open in website button.
        let right_col = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .vexpand(true)
            .build();
        column_size_group.add_widget(&right_col);

        let status_label = Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .build();
        status_label.add_css_class("poe2-overlay-hint");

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
        right_col.append(&results_stack);
        right_col.append(&open_web_btn);

        let divider = Separator::new(Orientation::Vertical);
        divider.add_css_class("poe2-vertical-separator");

        root.append(&left_col);
        root.append(&divider);
        root.append(&right_col);

        let base_controls: Rc<RefCell<BasePropertyControls>> =
            Rc::new(RefCell::new(BasePropertyControls::default()));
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
        let exchange_cb = Rc::clone(&on_exchange_search);
        search_btn.connect_clicked(move |_| {
            if let Some(curr) = currency_for_search.borrow().as_ref() {
                let idx = curr.quote_dropdown.selected() as usize;
                let have_id = QUOTE_CURRENCIES
                    .get(idx)
                    .map(|(id, _)| (*id).to_string())
                    .unwrap_or_else(|| "exalted".to_string());
                exchange_cb(curr.want_id.clone(), have_id, curr.stack_size);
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
            base_controls,
            currency_state,
            on_exchange_search,
            affixes_box,
            affix_rows,
            current_item,
            status_label,
            results_stack,
            results_box,
            results_scroll,
            open_web_btn,
            last_web_url,
        }
    }

    pub fn widget(&self) -> &GtkBox {
        &self.root
    }

    pub fn has_open_dropdown(&self) -> bool {
        if let Some(curr) = self.currency_state.borrow().as_ref() {
            let mut child = curr.quote_dropdown.first_child();
            while let Some(widget) = child {
                if let Ok(toggle) = widget.clone().downcast::<ToggleButton>()
                    && toggle.is_active()
                {
                    return true;
                }
                child = widget.next_sibling();
            }
        }
        false
    }

    pub fn load_currency_item(&self, item: ParsedItem, want_id: String) {
        self.clear_icon();
        self.clear_results();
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
            .unwrap_or(&item.base_type);
        let name_label = Label::builder()
            .label(primary_name)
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

        let quote_row = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(8)
            .margin_top(4)
            .build();

        let quote_label = Label::builder()
            .label("Price in")
            .xalign(0.0)
            .valign(Align::Center)
            .build();
        quote_label.add_css_class("poe2-settings-label");

        let labels: Vec<&str> = QUOTE_CURRENCIES.iter().map(|(_, label)| *label).collect();
        let quote_dropdown = DropDown::from_strings(&labels);
        quote_dropdown.set_hexpand(true);
        quote_dropdown.add_css_class("poe2-settings-dropdown");

        let default_have = default_quote_currency(&want_id);
        let default_idx = QUOTE_CURRENCIES
            .iter()
            .position(|(id, _)| *id == default_have)
            .unwrap_or(0);
        quote_dropdown.set_selected(default_idx as u32);

        let want_for_signal = want_id.clone();
        let exchange_cb = Rc::clone(&self.on_exchange_search);
        quote_dropdown.connect_selected_notify(move |dd| {
            let idx = dd.selected() as usize;
            let have_id = QUOTE_CURRENCIES
                .get(idx)
                .map(|(id, _)| (*id).to_string())
                .unwrap_or_else(|| "exalted".to_string());
            exchange_cb(want_for_signal.clone(), have_id, stack_size);
        });

        quote_row.append(&quote_label);
        quote_row.append(&quote_dropdown);
        self.item_meta_box.append(&quote_row);

        let hint = Label::builder()
            .label("Bulk Currency Exchange mode. Select quote currency to refresh.")
            .xalign(0.0)
            .wrap(true)
            .margin_top(6)
            .build();
        hint.add_css_class("poe2-overlay-hint");
        self.affixes_box.append(&hint);

        *self.currency_state.borrow_mut() = Some(CurrencyState {
            want_id,
            stack_size,
            quote_dropdown,
        });
        *self.current_item.borrow_mut() = Some(item);
        self.sync_icon_frame_size(None);
        self.set_status("Fetching live exchange rates...", false);
    }

    pub fn load_item(&self, item: ParsedItem) {
        *self.currency_state.borrow_mut() = None;
        self.clear_icon();
        self.clear_results();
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

        let mut controls = BasePropertyControls::default();

        if !item.base_type.is_empty() {
            let match_base_check = CheckButton::with_label(&format!("Match Base ({})", item.base_type));
            match_base_check.set_active(item.rarity == ItemRarity::Unique);
            match_base_check.add_css_class("poe2-affix-label");
            self.item_meta_box.append(&match_base_check);
            controls.match_base = Some(match_base_check);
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
        let sections: [(&str, AffixSlot); 6] = [
            ("Implicits", AffixSlot::Implicit),
            ("Enchants", AffixSlot::Enchant),
            ("Runes", AffixSlot::Rune),
            ("Prefixes", AffixSlot::Prefix),
            ("Suffixes", AffixSlot::Suffix),
            ("Modifiers", AffixSlot::Other),
        ];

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
                let (row_box, control) = build_affix_row(affix);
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
    ) {
        self.clear_results();
        self.results_stack.set_visible_child_name("list");
        self.results_scroll.vadjustment().set_value(0.0);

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

        for listing in &result.listings {
            let row = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(10)
                .build();
            row.add_css_class("poe2-listing-row");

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

            let trade_badge = Label::builder()
                .label(if listing.instant_buyout {
                    "Instant"
                } else {
                    "In-Person"
                })
                .valign(Align::Center)
                .build();
            trade_badge.add_css_class(if listing.instant_buyout {
                "poe2-badge-instant"
            } else {
                "poe2-badge-in-person"
            });

            row.append(&price_box);
            row.append(&info_col);
            row.append(&trade_badge);
            self.results_box.append(&row);
        }
    }

    pub fn show_exchange_results(
        &self,
        result: &ExchangeSearchResult,
        stack_size: u32,
        currency_icons: &HashMap<String, Vec<u8>>,
    ) {
        self.clear_results();
        self.results_stack.set_visible_child_name("list");
        self.results_scroll.vadjustment().set_value(0.0);

        if !result.query_id.is_empty() && !result.league.is_empty() {
            let url = exchange_website_url(&result.league, &result.query_id);
            *self.last_web_url.borrow_mut() = Some(url);
            self.open_web_btn.set_sensitive(true);
        } else {
            *self.last_web_url.borrow_mut() = None;
            self.open_web_btn.set_sensitive(false);
        }

        let summary = if let Some(median) = result.median_unit_price {
            if stack_size > 1 {
                format!(
                    "Median: ~{} {} / unit | Stack ({}): ~{} {} ({} offers)",
                    format_number(median),
                    result.have_id,
                    stack_size,
                    format_number(median * stack_size as f64),
                    result.have_id,
                    result.total
                )
            } else {
                format!(
                    "Median: ~{} {} / unit ({} offers in {})",
                    format_number(median),
                    result.have_id,
                    result.total,
                    result.league
                )
            }
        } else {
            format!("0 exchange offers in {}", result.league)
        };
        self.set_status(&summary, false);

        if result.offers.is_empty() {
            let empty = Label::builder()
                .label("No bulk exchange offers found for this currency pair.")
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

        for offer in &result.offers {
            let row = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(10)
                .build();
            row.add_css_class("poe2-listing-row");

            let price_box = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(5)
                .valign(Align::Center)
                .width_request(92)
                .build();

            let currency_key = offer.pay_currency.to_ascii_lowercase();
            if let Some(texture) = decoded_icons.get(&currency_key) {
                let currency_img = Image::builder()
                    .pixel_size(CURRENCY_ICON_PIXEL_SIZE)
                    .tooltip_text(&offer.pay_currency)
                    .valign(Align::Center)
                    .build();
                currency_img.set_paintable(Some(texture));

                let amount_label = Label::builder()
                    .label(&format_number(offer.unit_price))
                    .xalign(0.0)
                    .build();
                amount_label.add_css_class("poe2-listing-price");

                price_box.append(&currency_img);
                price_box.append(&amount_label);
            } else {
                let fallback_label = Label::builder()
                    .label(&format!(
                        "{} {}",
                        format_number(offer.unit_price),
                        offer.pay_currency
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

            let ratio_label = Label::builder()
                .label(&format!(
                    "{} {} -> {} {}",
                    format_number(offer.pay_amount),
                    offer.pay_currency,
                    format_number(offer.receive_amount),
                    offer.receive_currency
                ))
                .xalign(0.0)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            ratio_label.add_css_class("poe2-listing-name");

            let meta_label = Label::builder()
                .label(&format!("Stock: {} | @{}", offer.stock, offer.seller))
                .xalign(0.0)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            meta_label.add_css_class("poe2-listing-meta");

            info_col.append(&ratio_label);
            info_col.append(&meta_label);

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

fn build_affix_row(affix: &ParsedAffix) -> (GtkBox, AffixRowControl) {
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

    let min_entry = Entry::builder()
        .placeholder_text("min")
        .width_chars(4)
        .max_width_chars(6)
        .build();
    min_entry.add_css_class("poe2-bound-entry");
    if let Some(min_val) = affix.default_min {
        min_entry.set_text(&format_number(min_val));
    }

    let max_entry = Entry::builder()
        .placeholder_text("max")
        .width_chars(4)
        .max_width_chars(6)
        .build();
    max_entry.add_css_class("poe2-bound-entry");
    if let Some(max_val) = affix.default_max {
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
