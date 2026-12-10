use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, CheckButton, DropDown, Entry, Grid, Label, Orientation,
    StringList, ToggleButton,
};

use crate::config::{Config, HoldModifier, RangeMode, TradeStatus};
use crate::trade::LeagueInfo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsUpdate {
    pub hold_modifier: HoldModifier,
    pub trigger_key: String,
    pub league: String,
    pub trade_status: TradeStatus,
    pub range_mode: RangeMode,
    pub range_percent: u8,
    pub preload_icons: bool,
}

pub struct SettingsView {
    root: GtkBox,
    modifier_dropdown: DropDown,
    trigger_key_entry: Entry,
    league_dropdown: DropDown,
    status_dropdown: DropDown,
    range_mode_dropdown: DropDown,
    range_percent_entry: Entry,
    preload_icons_check: CheckButton,
    leagues: Rc<RefCell<Vec<LeagueInfo>>>,
    status_label: Label,
}

impl SettingsView {
    pub fn new(
        config: &Config,
        on_save: Rc<dyn Fn(SettingsUpdate) -> Result<String, String>>,
        on_back: Rc<dyn Fn()>,
    ) -> Self {
        let root = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(12)
            .build();

        let section = Label::builder()
            .label("SETTINGS")
            .xalign(0.0)
            .build();
        section.add_css_class("poe2-settings-section");

        // Single grid ensures column 0 (labels) and column 1 (controls) align with uniform widths.
        let grid = Grid::builder()
            .row_spacing(10)
            .column_spacing(16)
            .hexpand(true)
            .build();

        let modifier_dropdown = DropDown::from_strings(&HoldModifier::LABELS);
        modifier_dropdown.set_selected(config.overlay.hold_modifier.index());
        modifier_dropdown.set_hexpand(true);
        modifier_dropdown.set_halign(Align::Fill);
        modifier_dropdown.add_css_class("poe2-settings-dropdown");

        let trigger_key_entry = Entry::builder()
            .text(&config.hyprland.trigger_key)
            .placeholder_text("D")
            .hexpand(true)
            .halign(Align::Fill)
            .build();
        trigger_key_entry.add_css_class("poe2-settings-entry");

        let league_dropdown = DropDown::from_strings(&["Loading leagues..."]);
        league_dropdown.set_hexpand(true);
        league_dropdown.set_halign(Align::Fill);
        league_dropdown.add_css_class("poe2-settings-dropdown");

        let status_dropdown = DropDown::from_strings(&TradeStatus::LABELS);
        status_dropdown.set_selected(config.trade.status.index());
        status_dropdown.set_hexpand(true);
        status_dropdown.set_halign(Align::Fill);
        status_dropdown.add_css_class("poe2-settings-dropdown");

        let range_mode_dropdown = DropDown::from_strings(&RangeMode::LABELS);
        range_mode_dropdown.set_selected(config.trade.default_range.index());
        range_mode_dropdown.set_hexpand(true);
        range_mode_dropdown.set_halign(Align::Fill);
        range_mode_dropdown.add_css_class("poe2-settings-dropdown");

        let range_percent_entry = Entry::builder()
            .text(config.trade.default_range_percent.to_string())
            .placeholder_text("90")
            .hexpand(true)
            .halign(Align::Fill)
            .build();
        range_percent_entry.add_css_class("poe2-settings-entry");

        let preload_icons_check =
            CheckButton::with_label("Fetch uncached gear icons on open (uses API)");
        preload_icons_check.set_active(config.trade.preload_icons);
        preload_icons_check.set_halign(Align::Start);
        preload_icons_check.add_css_class("poe2-settings-label");

        attach_row(&grid, 0, "Hold Modifier", &modifier_dropdown);
        attach_row(&grid, 1, "Trigger Key", &trigger_key_entry);
        attach_row(&grid, 2, "League", &league_dropdown);
        attach_row(&grid, 3, "Trade", &status_dropdown);
        attach_row(&grid, 4, "Roll Range", &range_mode_dropdown);
        attach_row(&grid, 5, "Roll Percent %", &range_percent_entry);
        attach_row(&grid, 6, "Preload Icons", &preload_icons_check);

        let status_label = Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .build();

        let actions = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(8)
            .halign(Align::End)
            .margin_top(6)
            .build();

        let back_btn = Button::with_label("Back");
        back_btn.add_css_class("poe2-btn-secondary");

        let save_btn = Button::with_label("Save");
        save_btn.add_css_class("poe2-btn-primary");

        actions.append(&back_btn);
        actions.append(&save_btn);

        root.append(&section);
        root.append(&grid);
        root.append(&status_label);
        root.append(&actions);

        let leagues: Rc<RefCell<Vec<LeagueInfo>>> = Rc::new(RefCell::new(Vec::new()));

        back_btn.connect_clicked(move |_| {
            on_back();
        });

        let modifier_ref = modifier_dropdown.clone();
        let trigger_ref = trigger_key_entry.clone();
        let league_ref = league_dropdown.clone();
        let status_dd_ref = status_dropdown.clone();
        let range_mode_ref = range_mode_dropdown.clone();
        let range_pct_ref = range_percent_entry.clone();
        let preload_ref = preload_icons_check.clone();
        let leagues_ref = Rc::clone(&leagues);
        let status_label_ref = status_label.clone();
        save_btn.connect_clicked(move |_| {
            let selected_league = leagues_ref
                .borrow()
                .get(league_ref.selected() as usize)
                .map(|l| l.id.clone())
                .unwrap_or_default();

            let range_percent = match range_pct_ref.text().trim().parse::<u8>() {
                Ok(v) if (1..=100).contains(&v) => v,
                _ => {
                    status_label_ref.remove_css_class("poe2-settings-status-ok");
                    status_label_ref.add_css_class("poe2-settings-status-err");
                    status_label_ref.set_text("Roll Percent % must be a number between 1 and 100.");
                    status_label_ref.set_visible(true);
                    return;
                }
            };

            let update = SettingsUpdate {
                hold_modifier: HoldModifier::from_index(modifier_ref.selected()),
                trigger_key: trigger_ref.text().trim().to_string(),
                league: selected_league,
                trade_status: TradeStatus::from_index(status_dd_ref.selected()),
                range_mode: RangeMode::from_index(range_mode_ref.selected()),
                range_percent,
                preload_icons: preload_ref.is_active(),
            };

            status_label_ref.remove_css_class("poe2-settings-status-ok");
            status_label_ref.remove_css_class("poe2-settings-status-err");

            match on_save(update) {
                Ok(message) => {
                    status_label_ref.add_css_class("poe2-settings-status-ok");
                    status_label_ref.set_text(&message);
                    status_label_ref.set_visible(true);
                }
                Err(err) => {
                    status_label_ref.add_css_class("poe2-settings-status-err");
                    status_label_ref.set_text(&err);
                    status_label_ref.set_visible(true);
                }
            }
        });

        Self {
            root,
            modifier_dropdown,
            trigger_key_entry,
            league_dropdown,
            status_dropdown,
            range_mode_dropdown,
            range_percent_entry,
            preload_icons_check,
            leagues,
            status_label,
        }
    }

    pub fn widget(&self) -> &GtkBox {
        &self.root
    }

    pub fn has_open_dropdown(&self) -> bool {
        dropdown_is_open(&self.modifier_dropdown)
            || dropdown_is_open(&self.league_dropdown)
            || dropdown_is_open(&self.status_dropdown)
            || dropdown_is_open(&self.range_mode_dropdown)
    }

    pub fn set_leagues(&self, fetched: Vec<LeagueInfo>, preferred_league_id: &str) {
        if fetched.is_empty() {
            let model = StringList::new(&["No leagues loaded"]);
            self.league_dropdown.set_model(Some(&model));
            self.leagues.borrow_mut().clear();
            return;
        }

        let labels: Vec<&str> = fetched.iter().map(LeagueInfo::display_name).collect();
        let model = StringList::new(&labels);
        self.league_dropdown.set_model(Some(&model));

        let selected_idx = fetched
            .iter()
            .position(|l| l.id.eq_ignore_ascii_case(preferred_league_id))
            .unwrap_or(0);
        self.league_dropdown.set_selected(selected_idx as u32);
        *self.leagues.borrow_mut() = fetched;
    }

    pub fn load(&self, config: &Config) {
        self.modifier_dropdown
            .set_selected(config.overlay.hold_modifier.index());
        self.trigger_key_entry.set_text(&config.hyprland.trigger_key);
        self.status_dropdown
            .set_selected(config.trade.status.index());
        self.range_mode_dropdown
            .set_selected(config.trade.default_range.index());
        self.range_percent_entry
            .set_text(&config.trade.default_range_percent.to_string());
        self.preload_icons_check
            .set_active(config.trade.preload_icons);

        let leagues_guard = self.leagues.borrow();
        if !leagues_guard.is_empty() {
            let idx = leagues_guard
                .iter()
                .position(|l| l.id.eq_ignore_ascii_case(&config.trade.league))
                .unwrap_or(0);
            self.league_dropdown.set_selected(idx as u32);
        }
        self.status_label.set_visible(false);
    }
}

fn attach_row(grid: &Grid, row: i32, label_text: &str, widget: &impl IsA<gtk4::Widget>) {
    let label = Label::builder()
        .label(label_text)
        .xalign(0.0)
        .valign(Align::Center)
        .build();
    label.add_css_class("poe2-settings-label");
    grid.attach(&label, 0, row, 1, 1);
    grid.attach(widget, 1, row, 1, 1);
}

fn dropdown_is_open(dropdown: &DropDown) -> bool {
    let mut child = dropdown.first_child();
    while let Some(widget) = child {
        if let Ok(toggle) = widget.clone().downcast::<ToggleButton>()
            && toggle.is_active()
        {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}
