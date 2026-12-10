use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Label, Orientation, Window, cairo, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::Config;

pub struct ToastOverlay {
    window: Window,
    label: Label,
    hide_timer: Rc<RefCell<Option<glib::SourceId>>>,
    duration: Duration,
}

impl ToastOverlay {
    pub fn new(app: &gtk4::Application, config: &Config) -> Self {
        let window = Window::builder()
            .application(app)
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .can_focus(false)
            .default_width(config.toast.width)
            .build();

        window.add_css_class("poe2-toast-window");
        window.init_layer_shell();
        window.set_namespace(Some(&config.application.toast_namespace));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Top, true);
        window.set_margin(Edge::Top, config.toast.top_margin_px);

        // Make the toast strictly click-through so mouse clicks always reach PoE 2.
        window.connect_map(|win| {
            if let Some(surface) = win.surface() {
                let empty_region = cairo::Region::create();
                surface.set_input_region(Some(&empty_region));
            }
        });

        let card = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .hexpand(true)
            .halign(Align::Fill)
            .valign(Align::Center)
            .build();
        card.add_css_class("poe2-toast-card");

        let label = Label::builder()
            .wrap(true)
            .max_width_chars(56)
            .hexpand(true)
            .halign(Align::Center)
            .valign(Align::Center)
            .xalign(0.5)
            .justify(gtk4::Justification::Center)
            .can_focus(false)
            .focusable(false)
            .build();
        label.add_css_class("poe2-toast-label");

        card.append(&label);
        window.set_child(Some(&card));

        Self {
            window,
            label,
            hide_timer: Rc::new(RefCell::new(None)),
            duration: Duration::from_millis(config.toast.duration_ms),
        }
    }

    pub fn show(&self, message: &str) {
        if let Some(previous_source) = self.hide_timer.borrow_mut().take() {
            previous_source.remove();
        }

        self.label.set_text(message);
        self.window.set_visible(true);

        let window_weak = self.window.downgrade();
        let timer_ref = Rc::clone(&self.hide_timer);
        let source_id = glib::timeout_add_local_once(self.duration, move || {
            *timer_ref.borrow_mut() = None;
            if let Some(win) = window_weak.upgrade() {
                win.set_visible(false);
            }
        });
        *self.hide_timer.borrow_mut() = Some(source_id);
    }
}
