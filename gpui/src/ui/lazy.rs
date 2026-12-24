//! Builds only the conversation cards near the viewport; the others are blank boxes of the
//! height they had when last built. New content is built whole once, so the scroll range is
//! the true one.

use crate::model::PrDetail;
use gpui::{Bounds, Pixels, Window};
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long the width has to hold still before the cards out of view are measured again.
const SETTLE: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Card {
    height: f32,
    /// Measured at another width: good enough for the scroll range until it is built again.
    stale: bool,
}

#[derive(Default)]
pub struct Heights {
    content: u64,
    layout: u64,
    /// Measured width of the timeline.
    width: f32,
    cards: Vec<Option<Card>>,
    /// Build everything next frame: jumping to the end needs the true total height.
    pub measure_all: bool,
    changed: Option<Instant>,
    settling: bool,
}

impl Heights {
    fn outdate(&mut self) {
        for card in self.cards.iter_mut().flatten() {
            card.stale = true;
        }
        self.changed = Some(Instant::now());
    }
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
    /// `content` changes when the cards say something else, `layout` when the same cards
    /// wrap differently.
    pub fn new(
        heights: SharedHeights,
        content: u64,
        layout: u64,
        scroll: f32,
        viewport: f32,
    ) -> Self {
        let all = {
            let mut h = heights.borrow_mut();
            if h.content != content {
                h.content = content;
                h.layout = layout;
                h.cards.clear();
            } else if h.layout != layout {
                h.layout = layout;
                h.outdate();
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

    /// `None` to build the card, or the height of the box standing in for it.
    pub fn card(&mut self, child_index: usize) -> Option<f32> {
        let mut h = self.heights.borrow_mut();
        if self.index == h.cards.len() {
            h.cards.push(None);
        }
        let known = h.cards[self.index];
        // Never measured: built wherever it is, or the scroll range would fall short.
        // Above the bottom edge heights must be true, or content would jump.
        let build = self.all
            || known.is_none_or(|c| {
                self.y <= self.bottom && (c.stale || self.y + c.height >= self.top)
            });
        self.slots.push(Slot {
            card: self.index,
            child: child_index,
            gap: std::mem::take(&mut self.gap),
            built: build,
        });
        self.index += 1;
        self.y += known.map_or(0.0, |c| c.height);
        (!build).then(|| known.map_or(0.0, |c| c.height))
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
        move |children, window, cx| {
            let mut h = heights.borrow_mut();
            let Some(width) = children.first().map(|b| b.size.width.as_f32()) else {
                return;
            };
            if width != h.width {
                if h.width != 0.0 {
                    h.outdate();
                }
                h.width = width;
            }
            for slot in &slots {
                let (Some(card), Some(bounds)) =
                    (h.cards.get_mut(slot.card), children.get(slot.child))
                else {
                    continue;
                };
                if slot.built {
                    *card = Some(Card {
                        height: bounds.size.height.as_f32(),
                        stale: false,
                    });
                }
            }
            // Another frame only if it would build a card this one left blank: drawing one
            // for nothing queues two frames for each size while the window is resized.
            if builds_more(&slots, &h.cards, top, bottom) {
                window.request_animation_frame();
            }
            if !h.settling && h.cards.iter().flatten().any(|c| c.stale) {
                h.settling = true;
                drop(h);
                settle(heights.clone(), window, cx);
            }
        }
    }
}

/// Once the width has stopped changing, builds every card for one frame: until then the
/// ones out of view keep heights from the old width, and the scroll range is only close.
fn settle(heights: SharedHeights, window: &Window, cx: &mut gpui::App) {
    window
        .spawn(cx, async move |cx| {
            loop {
                cx.background_executor().timer(SETTLE).await;
                let mut h = heights.borrow_mut();
                if h.changed.is_none_or(|t| t.elapsed() >= SETTLE) {
                    h.settling = false;
                    h.measure_all = true;
                    break;
                }
            }
            cx.update(|window, _| window.refresh()).ok();
        })
        .detach();
}

/// Walks the cards as the next frame will, with the heights known now: is one in view that
/// was not built? The same sums as `card`, so a yes is always followed by building it.
fn builds_more(slots: &[Slot], cards: &[Option<Card>], top: f32, bottom: f32) -> bool {
    let mut y = 0.0;
    slots.iter().any(|slot| {
        y += slot.gap;
        let known = cards.get(slot.card).copied().flatten();
        let height = known.map_or(0.0, |c| c.height);
        // A pixel inside, so rounding can't ask for a frame that builds nothing.
        let wanted =
            known.is_none_or(|c| y <= bottom - 1.0 && (c.stale || y + height >= top + 1.0));
        y += height;
        wanted && !slot.built
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(heights: &SharedHeights, layout: u64, scroll: f32) -> Vec<bool> {
        let mut w = Walk::new(heights.clone(), 1, layout, scroll, 1000.0);
        (0..50)
            .map(|_| {
                // Tall enough that the space alone passes the bottom edge.
                w.gap(100.0);
                w.card(0).is_none()
            })
            .collect()
    }

    fn measured(height: f32) -> Option<Card> {
        Some(Card {
            height,
            stale: false,
        })
    }

    fn built(walk: &[bool]) -> Vec<usize> {
        (0..walk.len()).filter(|i| walk[*i]).collect()
    }

    #[test]
    fn new_content_is_built_whole_then_only_the_viewport() {
        let heights = SharedHeights::default();
        assert_eq!(built(&walk(&heights, 1, 0.0)).len(), 50);
        heights.borrow_mut().cards.fill(measured(100.0));
        assert_eq!(
            built(&walk(&heights, 1, 3000.0)),
            (12..=22).collect::<Vec<_>>()
        );
        heights.borrow_mut().measure_all = true;
        assert_eq!(built(&walk(&heights, 1, 0.0)).len(), 50);
    }

    #[test]
    fn a_new_width_rebuilds_down_to_the_viewport_and_keeps_the_range_below() {
        let heights = SharedHeights::default();
        walk(&heights, 1, 0.0);
        heights.borrow_mut().cards.fill(measured(100.0));
        assert_eq!(
            built(&walk(&heights, 2, 3000.0)),
            (0..=22).collect::<Vec<_>>()
        );
        // The ones below still stand for their old height in the scroll range.
        let h = heights.borrow();
        assert!(h.cards.iter().all(|c| c.is_some_and(|c| c.height == 100.0)));
        assert!(h.cards.iter().all(|c| c.is_some_and(|c| c.stale)));
    }

    fn slot(card: usize, built: bool) -> Slot {
        Slot {
            card,
            child: card,
            gap: 10.0,
            built,
        }
    }

    #[test]
    fn only_a_box_well_in_view_asks_for_a_frame() {
        let slots = [slot(0, true), slot(1, false)];
        // The second card starts at 10 + 500 + 10 = 520.
        let cards = [measured(500.0), measured(100.0)];
        assert!(!builds_more(&slots, &cards, 0.0, 520.0));
        assert!(!builds_more(&slots, &cards, 0.0, 520.9));
        assert!(builds_more(&slots, &cards, 0.0, 521.0));
        // Above the view: it ends at 620.
        assert!(!builds_more(&slots, &cards, 620.0, 1000.0));
        assert!(!builds_more(&slots, &cards, 619.5, 1000.0));
        assert!(builds_more(&slots, &cards, 619.0, 1000.0));
    }

    /// Whatever the scroll, the frames asked for come to an end, also after a new width.
    #[test]
    fn frames_stop_at_every_scroll_offset() {
        let real = |i: usize, layout: u64| 30.0 + (i as u64 * 37 * layout % 211) as f32 + 0.3;
        for scroll in (0..6000).step_by(7) {
            let heights = SharedHeights::default();
            for layout in [1, 2] {
                let mut frames = 0;
                loop {
                    let mut w = Walk::new(heights.clone(), 1, layout, scroll as f32, 860.0);
                    for i in 0..50 {
                        w.gap(16.0);
                        w.card(i);
                    }
                    let mut h = heights.borrow_mut();
                    for s in w.slots.iter().filter(|s| s.built) {
                        h.cards[s.card] = measured(real(s.card, layout));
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
        Walk::new(heights.clone(), key(&d), 0, 0.0, 1000.0).card(0);
        heights.borrow_mut().cards.fill(measured(321.0));
        Walk::new(heights.clone(), key(&d), 0, 0.0, 1000.0);
        assert_eq!(heights.borrow().cards, [measured(321.0)]);
        d.comments.nodes[0].body.push('x');
        Walk::new(heights.clone(), key(&d), 0, 0.0, 1000.0);
        assert!(heights.borrow().cards.is_empty());
    }
}
