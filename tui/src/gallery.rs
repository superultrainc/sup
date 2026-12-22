//! The full-screen viewer that steps through a PR's images.

use sup_core::images::ImageRef;
use sup_core::model::PrDetail;

use crate::ansi::{self, ellipsis, fit, spaces};
use crate::app::{App, clip};
use crate::images::{self, FULL_PREFIX, Job, Status};
use crate::term::Key;
use crate::{sys, ui};

pub struct Gallery {
    refs: Vec<ImageRef>,
    idx: usize,
    /// The current image, laid out for the screen.
    lines: Vec<String>,
}

impl Gallery {
    pub fn new(d: Option<&PrDetail>) -> Option<Gallery> {
        let refs = images::pr_images(d?);
        (!refs.is_empty()).then_some(Gallery {
            refs,
            idx: 0,
            lines: Vec::new(),
        })
    }

    /// Loads still needed for the current and next image.
    pub fn jobs(&self) -> Vec<Job> {
        let next = (self.idx + 1) % self.refs.len();
        [self.idx, next]
            .into_iter()
            .filter_map(|i| images::full_job(&self.refs[i]))
            .collect()
    }

    /// Draws the image as large as fits, or the inline copy until the full one
    /// has loaded. Runs in update, so its data goes out with the next frame.
    pub fn layout(&mut self, width: usize, height: usize) {
        let mut r = self.refs[self.idx].clone();
        let full = format!("{FULL_PREFIX}{}", r.url);
        if matches!(images::status(&full), Status::Ready) {
            r.url = full;
        }
        self.lines =
            images::image_lines_sized(&r, width.saturating_sub(2), height.saturating_sub(4));
    }
}

impl App {
    pub fn handle_gallery_key(&mut self, key: Key) {
        let Some(g) = &mut self.gallery else { return };
        let n = g.refs.len();
        match key.name.as_str() {
            "esc" | "q" | "i" => self.gallery = None,
            "right" | "l" | "j" | "n" | " " | "down" => g.idx = (g.idx + 1) % n,
            "left" | "h" | "k" | "p" | "up" => g.idx = (g.idx + n - 1) % n,
            "o" => {
                let url = images::source_url(&g.refs[g.idx].url);
                self.status = sys::open_url(&url).err().unwrap_or_default();
            }
            _ => {}
        }
        self.load_gallery();
    }

    pub fn gallery_view(&self) -> Vec<String> {
        let Some(g) = &self.gallery else {
            return Vec::new();
        };
        if self.height < 5 {
            return Vec::new();
        }
        let muted = ui::muted();
        let r = &g.refs[g.idx];
        let label = if r.alt.is_empty() {
            images::label(&r.url)
        } else {
            r.alt.clone()
        };
        let status = match images::status(&format!("{FULL_PREFIX}{}", r.url)) {
            Status::Loading => " · loading full size…",
            _ => "",
        };
        let head = format!(
            " {}{}{}{}",
            ui::text_bold().render(&format!("Image {} of {}", g.idx + 1, g.refs.len())),
            muted.render(" · "),
            ellipsis(&label, self.width.saturating_sub(30).max(10)),
            muted.render(status)
        );
        let mut out = vec![fit(&head, self.width), String::new()];
        let image_w = g.lines.iter().map(|l| ansi::width(l)).max().unwrap_or(0);
        let left = spaces(self.width.saturating_sub(image_w) / 2);
        let body = self.height - 3;
        out.resize(2 + body.saturating_sub(g.lines.len()) / 2, String::new());
        out.extend(g.lines.iter().map(|l| format!("{left}{l}")));
        out.resize(self.height - 1, String::new());
        let help = if self.status.is_empty() {
            " ←/→ previous / next · o open in browser · esc back".to_string()
        } else {
            format!(" {}", self.status)
        };
        out.push(ui::meta().render(&clip(&help, self.width.saturating_sub(1).max(20))));
        out
    }
}
