//! Completion popup of the query editor: keyboard navigation and drawing.

use eframe::egui::{self, Align2, Key, Modifiers, Order, Rect, Sense, TextStyle, pos2, vec2};
use rimble_core::completion::{Candidate, CandidateKind, Completion};

use crate::theme::palette;

const ROW_HEIGHT: f32 = 22.0;
const POPUP_WIDTH: f32 = 320.0;
const MAX_VISIBLE_ROWS: f32 = 10.0;
const BADGE_WIDTH: f32 = 22.0;

/// An open completion list.
pub struct Popup {
    pub completion: Completion,
    pub selected: usize,
    /// Cursor (character index) the list was computed for; moving it closes the list.
    pub cursor: usize,
    scroll_to_selected: bool,
}

impl Popup {
    pub fn new(completion: Completion, cursor: usize) -> Self {
        Self { completion, selected: 0, cursor, scroll_to_selected: true }
    }

    pub fn candidate(&self) -> Option<&Candidate> {
        self.completion.candidates.get(self.selected)
    }

    fn step(&mut self, delta: isize) {
        let len = self.completion.candidates.len() as isize;
        if len > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
            self.scroll_to_selected = true;
        }
    }
}

/// What the keyboard asked of the open list.
pub enum Command {
    Accept,
    Close,
}

/// Takes ↑ ↓ ↩ ⇥ ⎋ before the editor sees them (only while the list is open).
pub fn handle_keys(ui: &egui::Ui, popup: &mut Popup) -> Option<Command> {
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
            popup.step(1);
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
            popup.step(-1);
        }
        if i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, Key::Tab) {
            return Some(Command::Accept);
        }
        i.consume_key(Modifiers::NONE, Key::Escape).then_some(Command::Close)
    })
}

/// ⌃Space or ⌥⎋: open the list even when nothing is typed yet.
pub fn explicit_trigger(ui: &egui::Ui) -> bool {
    ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Space) || i.consume_key(Modifiers::ALT, Key::Escape))
}

/// Draws the list with its top-left at `at`. Returns the row clicked, and
/// whether the pointer is over the list (so the editor losing focus to a click
/// on it does not close it).
pub fn show(ctx: &egui::Context, id: egui::Id, at: egui::Pos2, popup: &mut Popup) -> (Option<usize>, bool) {
    let mut clicked = None;
    let area = egui::Area::new(id).order(Order::Foreground).fixed_pos(at).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).inner_margin(4).show(ui, |ui| {
            ui.set_width(POPUP_WIDTH);
            egui::ScrollArea::vertical().max_height(ROW_HEIGHT * MAX_VISIBLE_ROWS).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, candidate) in popup.completion.candidates.iter().enumerate() {
                    let selected = i == popup.selected;
                    let response = row(ui, candidate, selected);
                    if selected && popup.scroll_to_selected {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
    });
    popup.scroll_to_selected = false;
    (clicked, area.response.contains_pointer())
}

fn row(ui: &mut egui::Ui, c: &Candidate, selected: bool) -> egui::Response {
    let pal = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 4.0, pal.selection);
    } else if response.hovered() {
        painter.rect_filled(rect, 4.0, pal.row_hover);
    }
    let (badge, color) = match c.kind {
        CandidateKind::Column => ("C", pal.icon_key),
        CandidateKind::Table => ("T", pal.icon_table),
        CandidateKind::Keyword => ("K", pal.accent),
        CandidateKind::Function => ("F", pal.success),
    };
    let small = TextStyle::Small.resolve(ui.style());
    let mono = TextStyle::Monospace.resolve(ui.style());
    let badge_rect = Rect::from_min_size(rect.min, vec2(BADGE_WIDTH, rect.height()));
    painter.text(badge_rect.center(), Align2::CENTER_CENTER, badge, small.clone(), color);
    let label_pos = pos2(badge_rect.right() + 2.0, rect.center().y);
    let label = painter.text(label_pos, Align2::LEFT_CENTER, &c.label, mono, pal.text);
    if !c.detail.is_empty() && label.right() + 40.0 < rect.right() {
        painter.text(pos2(rect.right() - 6.0, rect.center().y), Align2::RIGHT_CENTER, &c.detail, small, pal.weak);
    }
    response
}
