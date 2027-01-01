//! Plays moving pictures. Its timers are its own, so a frame redraws the picture and lays out nothing.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use coffee::{Cx, Entity};

use crate::app::{PrTab, SupApp};
use crate::images::{ImageState, Picture};
use crate::piece::Piece;

pub struct Player {
    app: Entity<SupApp>,
    /// The pictures with a timer running.
    on: HashSet<String>,
}

enum Shown {
    Here,
    Away,
    Gone,
}

impl Player {
    pub fn new(app: Entity<SupApp>) -> Self {
        Self {
            app,
            on: HashSet::new(),
        }
    }

    pub fn play(&mut self, key: String, p: &Picture, cx: &mut Cx) {
        // Drawing never settles while one plays, and tests wait for that.
        let still = crate::widgets::STILL.load(std::sync::atomic::Ordering::Relaxed);
        let Some(wait) = p.reel.as_ref().and_then(|r| r.wait()) else {
            return;
        };
        if !still && !crate::reduce_motion() && self.on.insert(key.clone()) {
            self.after(cx, wait, key);
        }
    }

    fn after(&self, cx: &mut Cx, seconds: f32, key: String) {
        let me = cx.entity::<Self>();
        let wait = Duration::from_secs_f32(seconds);
        cx.after(wait, &me, move |this: &mut Self, cx| this.next(key, cx))
            .detach();
    }

    fn next(&mut self, key: String, cx: &mut Cx) {
        let app = self.app.read(cx);
        let picture = match app.images.get(&key) {
            Some(ImageState::Ready(p)) => p.clone(),
            _ => {
                self.on.remove(&key);
                return;
            }
        };
        let Some(reel) = picture.reel.clone() else {
            return;
        };
        match shown(app, &key, cx) {
            Shown::Gone => {
                self.on.remove(&key);
                return;
            }
            // Out of sight it waits where it is, as in a browser.
            Shown::Away => return self.after(cx, 0.4, key),
            Shown::Here => {}
        }
        let started = Instant::now();
        let me = cx.entity::<Self>();
        let work = move || (reel.next(), reel.wait());
        cx.spawn(&me, work, move |this: &mut Self, (frame, wait), cx| {
            if let Some(f) = frame {
                let p = &picture.pixels;
                p.update(0, 0, p.width(), p.height(), &f);
            }
            match wait {
                Some(w) => {
                    let left = w - started.elapsed().as_secs_f32();
                    this.after(cx, left.max(0.004), key);
                }
                None => {
                    this.on.remove(&key);
                }
            }
        });
    }
}

fn shown(app: &SupApp, key: &str, cx: &Cx) -> Shown {
    let hidden = !cx.is_headless() && crate::hidden_app();
    let look = |scroller: &str, pieces: &[Piece]| {
        let s = cx.scroll(scroller);
        let (from, to) = (s.offset.y, s.offset.y + s.viewport.h);
        let mut y = 0.0;
        let mut found = Shown::Gone;
        for p in pieces {
            if p.images().any(|k| k == key) {
                if y < to && y + p.h > from && !hidden {
                    return Shown::Here;
                }
                found = Shown::Away;
            }
            y += p.h;
        }
        found
    };
    let Some(v) = app.open() else {
        return look("preview", &app.preview_conv.pieces);
    };
    let enlarged = v
        .gallery
        .as_ref()
        .and_then(|g| g.images.get(g.index))
        .is_some_and(|i| i.0 == key);
    match v.tab {
        _ if enlarged && !hidden => Shown::Here,
        PrTab::Conversation => look("conv", &app.conv.pieces),
        PrTab::Files if !hidden => Shown::Here,
        _ => Shown::Away,
    }
}
