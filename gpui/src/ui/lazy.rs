//! Builds only the conversation cards near the viewport; the others are blank boxes of the
//! height they had when last built.

use crate::model::PrDetail;
use gpui::{Bounds, Pixels, Window};
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

#[derive(Default)]
pub struct Heights {
    key: u64,
    width: f32,
    /// Height of each card when last built; `None` until then, or once something changed.
    cards: Vec<Option<f32>>,
    /// Build everything next frame: jumping to the end needs the true total height.
    pub measure_all: bool,
}

pub type SharedHeights = Rc<RefCell<Heights>>;

/// What of a PR's content decides card heights, cheap enough for every frame: how many
/// there are of each and how long their texts are.
pub fn hash_shape(d: &PrDetail, h: &mut impl Hasher) {
    d.body.len().hash(h);
    d.comments.nodes.len().hash(h);
    for c in &d.comments.nodes {
        c.body.len().hash(h);
    }
    d.reviews.nodes.len().hash(h);
    for r in &d.reviews.nodes {
        (r.state.len(), r.body.len()).hash(h);
    }
    d.review_threads.nodes.len().hash(h);
    for t in &d.review_threads.nodes {
        (t.is_resolved, t.is_outdated, t.comments.nodes.len()).hash(h);
        for c in &t.comments.nodes {
            (c.body.len(), c.diff_hunk.len()).hash(h);
        }
    }
    d.all_commits.nodes.len().hash(h);
}

/// One frame's walk down the timeline, top to bottom.
struct Slot {
    card: usize,
    /// Child index in the timeline.
    child: usize,
    /// Space above, since the card before.
    gap: f32,
    at_least: f32,
    built: bool,
}

pub struct Walk {
    heights: SharedHeights,
    /// Visible range in content coordinates, with a margin.
    top: f32,
    bottom: f32,
    all: bool,
    y: f32,
    index: usize,
    slots: Vec<Slot>,
    /// Space since the last card.
    gap: f32,
}

impl Walk {
    pub fn new(heights: SharedHeights, key: u64, scroll: f32, viewport: f32) -> Self {
        let all = {
            let mut h = heights.borrow_mut();
            if h.key != key {
                h.key = key;
                h.cards.clear();
            }
            std::mem::take(&mut h.measure_all)
        };
        let margin = viewport * 0.5;
        Self {
            heights,
            top: scroll - margin,
            bottom: scroll + viewport + margin,
            all,
            y: 0.0,
            index: 0,
            slots: Vec::new(),
            gap: 0.0,
        }
    }

    /// Space between cards.
    pub fn gap(&mut self, height: f32) {
        self.y += height;
        self.gap += height;
    }

    /// `None` to build the card, or the height of the box standing in for it. `at_least` is
    /// a low guess for a card that was never built: only cards below the viewport keep it,
    /// so it changes the scroll range and never what is on screen.
    pub fn card(&mut self, child_index: usize, at_least: f32) -> Option<f32> {
        let mut h = self.heights.borrow_mut();
        if self.index == h.cards.len() {
            h.cards.push(None);
        }
        let known = h.cards[self.index];
        let height = known.unwrap_or(at_least);
        // Everything above the bottom edge must have a true height, or content would jump.
        let build =
            self.all || (self.y <= self.bottom && (known.is_none() || self.y + height >= self.top));
        self.slots.push(Slot {
            card: self.index,
            child: child_index,
            gap: std::mem::take(&mut self.gap),
            at_least,
            built: build,
        });
        self.index += 1;
        self.y += height;
        (!build).then_some(height)
    }

    /// Records the heights of the cards that were built. Pass to `on_children_prepainted`.
    pub fn finish(self) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut gpui::App) + 'static {
        let Walk {
            heights,
            slots,
            top,
            bottom,
            ..
        } = self;
        move |children, window, _| {
            let mut h = heights.borrow_mut();
            let Some(width) = children.first().map(|b| b.size.width.as_f32()) else {
                return;
            };
            let resized = width != h.width;
            h.width = width;
            for slot in &slots {
                let (Some(card), Some(bounds)) =
                    (h.cards.get_mut(slot.card), children.get(slot.child))
                else {
                    continue;
                };
                if slot.built {
                    *card = Some(bounds.size.height.as_f32());
                } else if resized {
                    *card = None;
                }
            }
            // Another frame only if it would build a card this one left blank: drawing one
            // for nothing queues two frames for each size while the window is resized.
            if builds_more(&slots, &h.cards, top, bottom) {
                window.request_animation_frame();
            }
        }
    }
}

/// Walks the cards as the next frame will, with the heights known now: is one in view that
/// was not built? The same sums as `card`, so a yes is always followed by building it.
fn builds_more(slots: &[Slot], cards: &[Option<f32>], top: f32, bottom: f32) -> bool {
    let mut y = 0.0;
    slots.iter().any(|slot| {
        y += slot.gap;
        let known = cards.get(slot.card).copied().flatten();
        let height = known.unwrap_or(slot.at_least);
        // A pixel inside, so rounding can't ask for a frame that builds nothing.
        let wanted = y <= bottom - 1.0 && (known.is_none() || y + height >= top + 1.0);
        y += height;
        wanted && !slot.built
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(heights: &SharedHeights, scroll: f32) -> Vec<bool> {
        let mut w = Walk::new(heights.clone(), 1, scroll, 1000.0);
        (0..50).map(|i| w.card(i, 100.0).is_none()).collect()
    }

    #[test]
    fn builds_the_viewport_and_every_unmeasured_card_above_it() {
        let heights = SharedHeights::default();
        // Never measured: everything down to the bottom margin, however far that is.
        let built = walk(&heights, 3000.0);
        assert_eq!(built.iter().filter(|b| **b).count(), 46);
        heights.borrow_mut().cards.fill(Some(100.0));
        let built = walk(&heights, 3000.0);
        let shown: Vec<usize> = (0..50).filter(|i| built[*i]).collect();
        assert_eq!(shown, (24..=45).collect::<Vec<_>>());
        heights.borrow_mut().measure_all = true;
        assert!(walk(&heights, 0.0).iter().all(|b| *b));
    }

    fn slot(card: usize, built: bool) -> Slot {
        Slot {
            card,
            child: card,
            gap: 10.0,
            at_least: 100.0,
            built,
        }
    }

    #[test]
    fn only_a_box_well_in_view_asks_for_a_frame() {
        let slots = [slot(0, true), slot(1, false)];
        // The second card starts at 10 + 500 + 10 = 520.
        let cards = [Some(500.0), Some(100.0)];
        assert!(!builds_more(&slots, &cards, 0.0, 520.0));
        assert!(!builds_more(&slots, &cards, 0.0, 520.9));
        assert!(builds_more(&slots, &cards, 0.0, 521.0));
        // Above the view: it ends at 620.
        assert!(!builds_more(&slots, &cards, 620.0, 1000.0));
        assert!(!builds_more(&slots, &cards, 619.5, 1000.0));
        assert!(builds_more(&slots, &cards, 619.0, 1000.0));
    }

    /// Whatever the scroll, the frames asked for come to an end.
    #[test]
    fn frames_stop_at_every_scroll_offset() {
        let real = |i: usize| 30.0 + (i * 37 % 211) as f32 + 0.3;
        for scroll in (0..6000).step_by(7) {
            let heights = SharedHeights::default();
            let mut frames = 0;
            loop {
                let mut w = Walk::new(heights.clone(), 1, scroll as f32, 860.0);
                for i in 0..50 {
                    w.gap(16.0);
                    w.card(i, 120.0);
                }
                let mut h = heights.borrow_mut();
                for s in w.slots.iter().filter(|s| s.built) {
                    h.cards[s.card] = Some(real(s.card));
                }
                let again = builds_more(&w.slots, &h.cards, w.top, w.bottom);
                drop(h);
                frames += 1;
                if !again {
                    break;
                }
                assert!(frames < 50, "scroll {scroll} never settles");
            }
        }
    }

    #[test]
    fn a_changed_body_length_drops_the_stored_height() {
        let key = |d: &PrDetail| {
            let mut h = std::hash::DefaultHasher::new();
            hash_shape(d, &mut h);
            h.finish()
        };
        let mut d = PrDetail::default();
        d.comments.nodes.push(Default::default());
        let heights = SharedHeights::default();
        Walk::new(heights.clone(), key(&d), 0.0, 1000.0).card(0, 100.0);
        heights.borrow_mut().cards.fill(Some(321.0));
        Walk::new(heights.clone(), key(&d), 0.0, 1000.0);
        assert_eq!(heights.borrow().cards, [Some(321.0)]);
        d.comments.nodes[0].body.push('x');
        Walk::new(heights.clone(), key(&d), 0.0, 1000.0);
        assert!(heights.borrow().cards.is_empty());
    }
}
