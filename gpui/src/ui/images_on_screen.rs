//! Knows which images are on screen: those are never evicted, and are loaded again if an
//! earlier eviction dropped them.

use super::SupApp;
use crate::images::ImageEntry;
use gpui::{IntoElement, RenderImage, Styled, WeakEntity, canvas};
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Default)]
pub struct Shown {
    pub urls: Rc<RefCell<HashSet<String>>>,
    /// Set by each render, for the elements that find an image missing.
    pub app: Option<WeakEntity<SupApp>>,
}

/// An image's size, and its pixels unless they were evicted or are still loading.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub render: Option<Arc<RenderImage>>,
}

impl SupApp {
    pub(crate) fn picture(&self, url: &str) -> Option<Picture> {
        if let Some(ImageEntry::Ready(loaded)) = self.image_cache.get(url) {
            return Some(Picture {
                width: loaded.width,
                height: loaded.height,
                scale: loaded.scale,
                render: Some(loaded.render.clone()),
            });
        }
        let &(width, height, scale) = self.image_sizes.get(url)?;
        Some(Picture {
            width,
            height,
            scale,
            render: None,
        })
    }

    /// An invisible child filling the box an image is shown in (the box must be `relative`).
    pub(crate) fn watch_image(&self, url: &str) -> impl IntoElement {
        let shown = self.images_on_screen.urls.clone();
        let app = self.images_on_screen.app.clone();
        let missing = !self.image_cache.contains_key(url);
        let url = url.to_string();
        canvas(
            move |bounds, window, cx| {
                if !window.content_mask().bounds.intersects(&bounds) {
                    return;
                }
                if missing {
                    let url = url.clone();
                    let app = app.clone();
                    cx.defer(move |cx| {
                        if let Some(app) = app {
                            let _ = app.update(cx, |app, cx| app.request_image(&url, cx));
                        }
                    });
                }
                shown.borrow_mut().insert(url);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// Pops the oldest keys until `bytes` fits `budget`, skipping those `keep` wants. `remove`
/// drops one and says how many bytes it held.
pub fn evict(
    order: &mut VecDeque<String>,
    bytes: &mut usize,
    budget: usize,
    keep: impl Fn(&str) -> bool,
    mut remove: impl FnMut(&str) -> usize,
) {
    let mut ix = 0;
    while *bytes > budget && ix < order.len() {
        if keep(&order[ix]) {
            ix += 1;
        } else if let Some(key) = order.remove(ix) {
            *bytes = bytes.saturating_sub(remove(&key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 95 images, three on screen at a time, scrolled to the bottom and back to the top.
    #[test]
    fn scrolling_down_and_up_leaves_nothing_on_screen_unloaded() {
        const SIZE: usize = 4;
        let key = |i: usize| format!("img-{i}");
        for budget in [3 * SIZE, 2 * SIZE, 0] {
            let mut order = VecDeque::new();
            let mut loaded = HashSet::new();
            let mut bytes = 0;
            let mut loads = 0;
            for top in (0..=92).chain((0..92).rev()) {
                let shown: HashSet<String> = (top..top + 3).map(key).collect();
                // Loads finish one at a time, each followed by an eviction.
                for k in (top..top + 3).map(key) {
                    if !loaded.contains(&k) {
                        loads += 1;
                        loaded.insert(k.clone());
                        order.push_back(k.clone());
                        bytes += SIZE;
                        evict(
                            &mut order,
                            &mut bytes,
                            budget,
                            |o| o == k || shown.contains(o),
                            |o| {
                                loaded.remove(o);
                                SIZE
                            },
                        );
                    }
                }
                assert!(shown.iter().all(|k| loaded.contains(k)), "top {top}");
                assert!(bytes <= budget.max(3 * SIZE));
            }
            // One load per image newly scrolled into view: nothing is fetched in a loop.
            assert!(loads <= 95 + 92, "{loads} loads at budget {budget}");
        }
    }
}
