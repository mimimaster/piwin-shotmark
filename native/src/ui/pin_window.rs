//! Floating always-on-top screenshot pin windows (F13):
//! borderless, shadow, draggable body, Esc or hover/focus close button.

use cpui::{ButtonVariant, Color, CursorIcon, Key, Sizing, Style, Ui};
use cpui_icons::IconName;

use crate::app::locale::DesktopLocale;
use crate::app::session::PinEntry;
use crate::platform::{self, PlatformWindowKind};

pub fn render_pin_ui(
    ui: &mut Ui<'_>,
    entry: &mut PinEntry,
    configured: &mut bool,
    locale: DesktopLocale,
) -> bool {
    if !*configured {
        *configured = true;
        use cpui::raw_window_handle::HasWindowHandle;
        if let Ok(handle) = ui.window_handle() {
            let _ = platform::configure_window(handle.as_raw(), PlatformWindowKind::Pin);
        }
    }

    if ui.key_pressed(Key::Escape) {
        return true;
    }

    let mut close_clicked = false;
    let (_, body) = ui
        .container(
            Style::default()
                .w(Sizing::FILL)
                .h(Sizing::FILL)
                .rounded(6)
                .bg(Color::hex(0x111111))
                .border(1.0, Color::hex(0x000000).alpha(0.35)),
        )
        .children_with_response(|ui| {
            let img = ui
                .image(&entry.bitmap)
                .size(entry.logical_width, entry.logical_height)
                .response();
            if img.pressed() {
                ui.drag_window();
            }
            if img.hovered() || img.pressed() {
                ui.set_cursor(CursorIcon::Move);
            }

            if entry.hovered {
                let close_label = locale.pin_close_label();
                ui.container(
                    Style::row()
                        .absolute()
                        .top(6)
                        .left((entry.logical_width - 28.0).max(4.0))
                        .rounded(11)
                        .bg(Color::hex(0x141210).alpha(0.78)),
                )
                .children(|ui| {
                    let btn = ui
                        .button(close_label)
                        .icon(IconName::Close)
                        .icon_only()
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .tooltip(close_label);
                    if btn.clicked() {
                        close_clicked = true;
                    }
                });
            }
        });

    entry.hovered = body.hovered() || body.pressed();
    if body.pressed() && !close_clicked {
        ui.drag_window();
    }

    close_clicked
}
