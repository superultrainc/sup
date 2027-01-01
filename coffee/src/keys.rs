//! Keyboard: whatever is on top takes the key first, as in the GPUI app.

use coffee::*;

use crate::app::{Act, Confirm, PrTab, Search, SupApp, Write, reveal};

impl SupApp {
    pub fn on_cmd_enter(&mut self, cx: &mut Cx) {
        if self.modal.is_some() {
            return self.run(Act::Submit, cx);
        }
        let focused = self.open().and_then(|v| {
            let keys = v
                .detail
                .as_ref()?
                .review_threads
                .nodes
                .iter()
                .map(crate::diff::thread_key);
            keys.into_iter()
                .find(|k| cx.is_focused(&format!("reply:{k}")))
        });
        if let Some(k) = focused {
            self.run(Act::SendReply(k), cx);
        }
    }

    pub fn on_key(&mut self, e: &Event, cx: &mut Cx) {
        crate::power::note_user_input();
        if e.mods.cmd {
            return;
        }
        if e.mods.ctrl && e.key == "c" {
            return cx.quit();
        }
        if self.modal.is_some() {
            return self.modal_key(e, cx);
        }
        if e.mods.ctrl && e.key == "k" {
            return self.run(Act::Palette, cx);
        }
        if self.detail_open {
            self.detail_key(e, cx);
        } else {
            self.list_key(e, cx);
        }
    }

    /// Keys that do the same on the list and in an open PR.
    fn pr_key(&mut self, typed: &str, cx: &mut Cx) -> bool {
        let act = match typed {
            "m" => Act::Merge,
            "A" => Act::Ask(Confirm::Approve),
            "D" => Act::Write(Write::RequestChanges),
            "M" => Act::Write(Write::Comment),
            "W" => Act::ToggleDraft,
            "X" => Act::Ask(Confirm::Close),
            "o" => Act::Browser,
            "e" => Act::OpenIn(None),
            "c" => Act::CopyLink,
            "t" => Act::Themes,
            "?" => Act::Help,
            _ => return false,
        };
        self.run(act, cx);
        true
    }

    fn list_key(&mut self, e: &Event, cx: &mut Cx) {
        if cx.is_focused("search") {
            match e.key {
                "escape" if !self.filter.filter_text.is_empty() => {
                    self.filter.filter_text.clear();
                    self.refilter(false, cx);
                }
                "escape" | "enter" => cx.blur(),
                "down" => self.select(self.cursor + 1, cx),
                "up" => self.select(self.cursor.saturating_sub(1), cx),
                _ => {}
            }
            return;
        }
        if e.mods.ctrl {
            let by = match e.key {
                "d" => 260.0,
                "u" => -260.0,
                _ => return,
            };
            return scroll_by(cx, "preview", by);
        }
        self.status = None;
        let last = self.filtered.len().saturating_sub(1);
        match e.key {
            "escape" if self.preview => return self.run(Act::TogglePreview, cx),
            "escape" => return self.run(Act::ClearFilters, cx),
            "up" => return self.select(self.cursor.saturating_sub(1), cx),
            "down" => return self.select(self.cursor + 1, cx),
            "pageup" => return self.select(self.cursor.saturating_sub(15), cx),
            "pagedown" => return self.select(self.cursor + 15, cx),
            "home" => return self.select(0, cx),
            "end" => return self.select(last, cx),
            "enter" => return self.run(Act::OpenPr(PrTab::Conversation), cx),
            "space" => return self.run(Act::TogglePreview, cx),
            _ => {}
        }
        match e.text {
            "j" => self.select(self.cursor + 1, cx),
            "k" => self.select(self.cursor.saturating_sub(1), cx),
            "g" => self.select(0, cx),
            "G" => self.select(last, cx),
            "/" => self.run(Act::Search, cx),
            "a" => self.run(Act::ToggleMyPrs, cx),
            "r" => self.run(Act::ToggleMyReviews, cx),
            "R" => self.run(Act::Refresh, cx),
            "s" => self.run(Act::CycleStatus(1), cx),
            "S" => self.run(Act::CycleStatus(-1), cx),
            "p" => self.run(Act::CycleRepo(1), cx),
            "P" => self.run(Act::CycleRepo(-1), cx),
            "v" => self.run(Act::OpenPr(PrTab::Conversation), cx),
            "d" => self.run(Act::OpenPr(PrTab::Files), cx),
            "O" => self.run(Act::BrowserAll, cx),
            typed => {
                self.pr_key(typed, cx);
            }
        }
    }

    fn detail_key(&mut self, e: &Event, cx: &mut Cx) {
        let Some(v) = self.open_mut() else { return };
        let tab = v.tab;
        if v.gallery.is_some() {
            match e.key {
                "escape" | "q" | "i" => self.run(Act::CloseGallery, cx),
                "right" | "l" | "space" => self.run(Act::GalleryStep(1), cx),
                "left" | "h" => self.run(Act::GalleryStep(-1), cx),
                _ => {}
            }
            return;
        }
        if let Some(s) = v.search.as_mut()
            && s.typing
        {
            match e.key {
                "enter" if s.text.is_empty() => {
                    v.search = None;
                    cx.blur();
                }
                "enter" | "down" => self.find_step(1, cx),
                "up" => self.find_step(-1, cx),
                "escape" => {
                    v.search = None;
                    cx.blur();
                }
                _ => {}
            }
            return;
        }
        // Escape in a reply gives the keys back to the page.
        let replying = v.detail.as_ref().is_some_and(|d| {
            let mut keys = d.review_threads.nodes.iter().map(crate::diff::thread_key);
            keys.any(|k| cx.is_focused(&format!("reply:{k}")))
        });
        if replying {
            if e.key == "escape" {
                cx.blur();
            }
            return;
        }
        if e.key == "escape" && v.search.take().is_some() {
            return;
        }
        let files = tab == PrTab::Files;
        let key = scroller(tab);
        let page = cx.scroll(key).viewport.h - 40.0;
        if e.mods.ctrl {
            let by = match e.key {
                "d" => page / 2.0,
                "u" => -page / 2.0,
                "f" => page,
                "b" => -page,
                _ => return,
            };
            return scroll_by(cx, key, by);
        }
        match (e.key, e.text) {
            ("escape" | "backspace" | "left", _) | (_, "q") => return self.run(Act::ClosePr, cx),
            ("tab", _) => {
                return self.run(Act::Tab(tab.step(if e.mods.shift { 3 } else { 1 })), cx);
            }
            ("down", _) | (_, "j") => return scroll_by(cx, key, 72.0),
            ("up", _) | (_, "k") => return scroll_by(cx, key, -72.0),
            ("space" | "pagedown", _) => return scroll_by(cx, key, page),
            ("pageup", _) => return scroll_by(cx, key, -page),
            ("home", _) | (_, "g") => return cx.scroll_to(key, pt(0.0, 0.0), false),
            ("end", _) | (_, "G") => return scroll_by(cx, key, 1e7),
            _ => {}
        }
        if let Some(t) = PrTab::from_digit(e.text) {
            return self.run(Act::Tab(t), cx);
        }
        match e.text {
            "]" if files => self.run(Act::StepFile(1), cx),
            "[" if files => self.run(Act::StepFile(-1), cx),
            "n" if files => self.run(Act::StepThread(1), cx),
            "N" if files => self.run(Act::StepThread(-1), cx),
            "s" if files => self.run(Act::CycleLayout, cx),
            "w" if files => self.run(Act::ToggleWrap, cx),
            "x" if files => {
                let y = cx.scroll_offset("diff").y + 1.0;
                let at = self.open().map_or(0, |v| v.diff.file_at(y));
                self.run(Act::ToggleFile(at), cx);
            }
            "d" => self.run(Act::Tab(PrTab::Files), cx),
            "i" => self.run(Act::Gallery, cx),
            "/" => self.run(Act::Search, cx),
            "R" => self.run(Act::Reload, cx),
            "r" => self.run(Act::EditReviewers, cx),
            "l" => self.run(Act::EditLabels, cx),
            typed => {
                self.pr_key(typed, cx);
            }
        }
    }

    // ---- Find in a tab ----

    pub fn start_find(&mut self, cx: &mut Cx) {
        let Some(v) = self.open_mut() else { return };
        let s = v.search.get_or_insert(Search {
            typing: true,
            text: String::new(),
            hits: Vec::new(),
            at: 0,
            laid: String::new(),
        });
        s.typing = true;
        cx.focus("find");
    }

    pub fn find(&mut self, q: &str, cx: &mut Cx) {
        let hits = self.hits(q);
        let laid = self.laid_key().to_string();
        let Some(s) = self.open_mut().and_then(|v| v.search.as_mut()) else {
            return;
        };
        (s.text, s.hits, s.at, s.laid) = (q.to_string(), hits, 0, laid);
        self.find_step(0, cx);
    }

    /// Finds again if the rows aren't the ones that were searched, staying near the hit it was on.
    pub fn refind(&mut self) {
        let Some(s) = self.open().and_then(|v| v.search.as_ref()) else {
            return;
        };
        if s.laid == self.laid_key() {
            return;
        }
        let hits = self.hits(&s.text);
        let laid = self.laid_key().to_string();
        if let Some(s) = self.open_mut().and_then(|v| v.search.as_mut()) {
            s.at = s.at.min(hits.len().saturating_sub(1));
            (s.hits, s.laid) = (hits, laid);
        }
    }

    /// Names what is laid out in the tab that is open.
    fn laid_key(&self) -> &str {
        match self.open() {
            Some(v) if v.tab == PrTab::Files => v.diff.rows_key(),
            Some(v) if v.tab == PrTab::Conversation => &self.conv.key,
            _ => &self.tab_rows.key,
        }
    }

    /// Where `q` is on the tab that is open: rows of its scroller.
    fn hits(&self, q: &str) -> Vec<usize> {
        let want = q.trim().to_lowercase();
        let has = |s: &str| s.to_lowercase().contains(&want);
        let laid = |l: &crate::app::Laid| -> Vec<usize> {
            l.pieces
                .iter()
                .enumerate()
                .filter(|(_, p)| has(&p.text()))
                .map(|(i, _)| i)
                .collect()
        };
        match self.open() {
            None => Vec::new(),
            _ if want.is_empty() => Vec::new(),
            Some(v) if v.tab == PrTab::Files => v.diff.find(&has),
            Some(v) if v.tab == PrTab::Conversation => laid(&self.conv),
            _ => laid(&self.tab_rows),
        }
    }

    pub fn find_step(&mut self, by: isize, cx: &mut Cx) {
        let Some(v) = self.open_mut() else { return };
        let tab = v.tab;
        let Some(s) = v.search.as_mut().filter(|s| !s.hits.is_empty()) else {
            return;
        };
        s.at = (s.at as isize + by).rem_euclid(s.hits.len() as isize) as usize;
        let row = s.hits[s.at];
        let y = match tab {
            PrTab::Files => v.diff.tops[row],
            PrTab::Conversation => self.conv.pieces[..row].iter().map(|p| p.h).sum(),
            _ => self.tab_rows.pieces[..row].iter().map(|p| p.h).sum(),
        };
        reveal(cx, scroller(tab), (y - 60.0).max(0.0), 160.0);
    }
}

pub fn scroller(tab: PrTab) -> &'static str {
    match tab {
        PrTab::Conversation => "conv",
        PrTab::Files => "diff",
        _ => "rows",
    }
}

pub fn scroll_by(cx: &mut Cx, key: &str, by: f32) {
    let s = cx.scroll(key);
    let end = (s.content.h - s.viewport.h).max(0.0);
    cx.scroll_to(
        key,
        pt(s.offset.x, (s.offset.y + by).clamp(0.0, end)),
        false,
    );
}
