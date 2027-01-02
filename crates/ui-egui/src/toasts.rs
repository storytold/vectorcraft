//! Toast notifications centered at the top of the document view area, just under the file name tabs.

use std::time::Duration;

use craft::theme::variant::Tone;
use craft::ui::contract::{Politeness, Props as _, Show as _};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::runtime::toast::MAX_CARDS;
use egui::{Align2, Context, Id, Order, Pos2, Rect, Ui, pos2};

/// Vertical gap below the top of the document view area (below the file name tabs).
pub(crate) const TOP_INSET: f32 = 10.0;

#[derive(Clone, Debug)]
struct ToastEntry {
    id: u64,
    message: String,
    tone: Tone,
    duration: f64,
    remaining: f64,
    held: bool,
}

#[derive(Clone, Debug, Default)]
struct Queue {
    next_id: u64,
    last_time: Option<f64>,
    cards: Vec<ToastEntry>,
}

fn queue_id() -> Id {
    Id::unique("vc_top_toasts")
}

/// Top-center point inside `area` (just under the file name tabs).
pub(crate) fn anchor_point(area: Rect) -> Pos2 {
    pos2(area.center().x, area.top() + TOP_INSET)
}

fn push(queue: &mut Queue, message: String, tone: Tone, seconds: f64) {
    queue.next_id += 1;
    let duration = if seconds.is_finite() && seconds > 0.0 { seconds } else { f64::from(craft::ui::runtime::toast::TIMEOUT) };
    queue.cards.push(ToastEntry { id: queue.next_id, message, tone, duration, remaining: duration, held: false });
    while queue.cards.len() > MAX_CARDS {
        queue.cards.remove(0);
    }
}

fn advance(queue: &mut Queue, now: f64) {
    let dt = queue.last_time.map_or(0.0, |prev| (now - prev).max(0.0));
    queue.last_time = Some(now);
    queue.cards.retain_mut(|card| {
        if card.held {
            card.remaining = card.duration;
            return true;
        }
        card.remaining -= dt;
        card.remaining > 0.0
    });
    if queue.cards.is_empty() {
        queue.last_time = None;
    }
}

/// Enqueues `incoming` toasts and renders active ones centered at the top of `area` (under the
/// document tabs), falling back to the window's content rect when no view area is present.
pub(crate) fn show(ui: &mut Ui, area: Option<Rect>, incoming: Vec<(String, Tone, f64)>) {
    if ui.is_sizing_pass() {
        return;
    }
    let ctx = ui.ctx().clone();
    let now = ctx.input(|i| i.time);
    let cards = ctx.data_mut(|d| {
        let queue = d.get_temp_mut_or_default::<Queue>(queue_id());
        advance(queue, now);
        for (message, tone, seconds) in incoming {
            push(queue, message, tone, seconds);
        }
        queue.cards.clone()
    });
    if cards.is_empty() {
        return;
    }

    let bounds = area.filter(|r| r.is_positive()).unwrap_or_else(|| ctx.content_rect());
    let anchor = anchor_point(bounds);
    let mut updates: Vec<(u64, bool, bool)> = Vec::with_capacity(cards.len());
    egui::Area::new(queue_id()).order(Order::Foreground).interactable(true).constrain(false).pivot(Align2::CENTER_TOP).fixed_pos(anchor).show(
        &ctx,
        |ui| {
            ui.set_max_width((bounds.width() - 24.0).clamp(160.0, 560.0));
            ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                for card in &cards {
                    let out = Notice::new(card.tone, card.message.clone())
                        .layout(NoticeLayout::Toast)
                        .announce(Politeness::Polite)
                        .dismiss()
                        .id_salt(card.id)
                        .show(ui);
                    let held = out.response.contains_pointer();
                    updates.push((card.id, held, out.dismissed));
                }
            });
        },
    );

    let next_wake = ctx.data_mut(|d| {
        let queue = d.get_temp_mut_or_default::<Queue>(queue_id());
        for (id, held, dismissed) in updates {
            if dismissed {
                queue.cards.retain(|c| c.id != id);
            } else if let Some(card) = queue.cards.iter_mut().find(|c| c.id == id) {
                card.held = held;
            }
        }
        if queue.cards.is_empty() {
            queue.last_time = None;
            None
        } else {
            queue.cards.iter().filter(|c| !c.held).map(|c| c.remaining).reduce(f64::min)
        }
    });
    request_repaint(&ctx, next_wake);
}

fn request_repaint(ctx: &Context, next_wake: Option<f64>) {
    if let Some(remaining) = next_wake {
        ctx.request_repaint_after(Duration::from_secs_f64(remaining.max(0.05)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_is_centered_at_top_under_document_tabs() {
        let view = Rect::from_min_max(pos2(60.0, 120.0), pos2(1060.0, 720.0));
        let p = anchor_point(view);
        assert_eq!(p, pos2(560.0, 120.0 + TOP_INSET));
    }

    #[test]
    fn queue_caps_at_max_cards_expires_and_pauses_while_hovered() {
        let mut q = Queue::default();
        push(&mut q, "One".into(), Tone::Info, 4.0);
        push(&mut q, "Two".into(), Tone::Good, 4.0);
        push(&mut q, "Three".into(), Tone::Warn, 4.0);
        push(&mut q, "Four".into(), Tone::Bad, 4.0);
        assert_eq!(q.cards.iter().map(|c| c.message.as_str()).collect::<Vec<_>>(), vec!["Two", "Three", "Four"]);

        advance(&mut q, 10.0);
        q.cards[0].held = true;
        advance(&mut q, 12.5);
        assert_eq!(q.cards.len(), 3);
        assert_eq!(q.cards[0].remaining, 4.0, "hovered toast resets timer");
        assert!((q.cards[1].remaining - 1.5).abs() < 1e-6);

        q.cards[0].held = false;
        advance(&mut q, 14.5);
        assert_eq!(q.cards.iter().map(|c| c.message.as_str()).collect::<Vec<_>>(), vec!["Two"]);
        advance(&mut q, 19.0);
        assert!(q.cards.is_empty());
        assert!(q.last_time.is_none());
    }
}
