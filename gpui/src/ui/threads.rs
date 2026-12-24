//! What the inline review threads on the Files tab do: collapse, reply, resolve.

use chrono::Utc;
use gpui::Context;

use crate::github;
use crate::model::{Actor, Comment, PR, ReviewThread, login};
use crate::ui::SupApp;
use crate::ui::diff_view::DiffRow;
use crate::ui::pr_view::PrTab;
use crate::ui::text_input::TextInputState;

/// Names a thread by what a refetch keeps, so state survives data cached without ids.
pub fn thread_key(t: &ReviewThread) -> String {
    let first = t.comments.nodes.first();
    format!(
        "{}:{}:{:?}:{:?}:{}",
        t.path,
        t.diff_side,
        t.original_line,
        first.and_then(|c| c.created_at),
        first.map_or("", |c| login(&c.author)),
    )
}

/// One thread's state, kept in memory only.
#[derive(Debug)]
pub struct ThreadUi {
    /// `None` until clicked: resolved threads start collapsed, the rest open.
    collapsed: Option<bool>,
    pub input: TextInputState,
    pub sending: bool,
    pub resolving: bool,
}

impl Default for ThreadUi {
    fn default() -> Self {
        Self {
            collapsed: None,
            input: TextInputState::multiline(String::new()),
            sending: false,
            resolving: false,
        }
    }
}

impl ThreadUi {
    pub fn is_collapsed(&self, resolved: bool) -> bool {
        self.collapsed.unwrap_or(resolved)
    }

    pub fn toggle(&mut self, resolved: bool) {
        self.collapsed = Some(!self.is_collapsed(resolved));
    }

    /// The reply to post, if there is one and none is already on its way.
    fn start_send(&mut self) -> Option<String> {
        let body = self.input.text.trim();
        if self.sending || body.is_empty() {
            return None;
        }
        self.sending = true;
        Some(body.to_string())
    }

    fn finish_send(&mut self, sent: bool) {
        self.sending = false;
        if sent {
            self.input.clear();
        }
    }

    fn finish_resolve(&mut self, done: bool) {
        self.resolving = false;
        if done {
            // Follow the new state: GitHub folds a thread once it is resolved.
            self.collapsed = None;
        }
    }
}

impl SupApp {
    pub(super) fn thread_ui_key(pr_key: &str, key: &str) -> String {
        format!("{pr_key}\n{key}")
    }

    pub fn thread_ui(&self, pr_key: &str, key: &str) -> Option<&ThreadUi> {
        self.threads.get(&Self::thread_ui_key(pr_key, key))
    }

    fn thread_ui_mut(&mut self, pr_key: &str, key: &str) -> &mut ThreadUi {
        self.threads
            .entry(Self::thread_ui_key(pr_key, key))
            .or_default()
    }

    /// The open PR's thread drawn under `key`.
    fn shown_thread(&self, key: &str) -> Option<(&PR, &ReviewThread)> {
        let v = self.detail.as_ref()?;
        let t = v.detail.as_ref()?.review_threads.nodes.iter();
        let t = t.into_iter().find(|t| thread_key(t) == key)?;
        Some((&v.pr, t))
    }

    /// The thread whose reply field has the keyboard; `None` once it is no longer on show.
    pub(super) fn reply_thread(&self) -> Option<(String, String)> {
        let v = self.detail.as_ref()?;
        // The gallery and the merge menu take the keyboard from the field behind them.
        let covered = v.gallery.is_some() || v.merge_menu_open;
        if !self.detail_open || v.tab != PrTab::Files || covered {
            return None;
        }
        let key = v.reply_focus.as_ref()?;
        let (pr, t) = self.shown_thread(key)?;
        let pr_key = pr.key();
        let collapsed = self
            .thread_ui(&pr_key, key)
            .map_or(t.is_resolved, |ui| ui.is_collapsed(t.is_resolved));
        (!collapsed && !t.id.is_empty()).then(|| (pr_key, key.clone()))
    }

    pub fn focus_reply(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(v) = self.detail.as_mut() else {
            return;
        };
        v.reply_focus = Some(key.to_string());
        // Only one field has the keyboard.
        if let Some(s) = v.search.as_mut() {
            s.typing = false;
        }
        self.filter_mode = false;
        let pr_key = v.pr.key();
        self.thread_ui_mut(&pr_key, key);
        cx.notify();
    }

    pub fn blur_reply(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(v) = self.detail.as_mut()
            && v.reply_focus.as_deref() == Some(key)
        {
            v.reply_focus = None;
            cx.notify();
        }
    }

    /// Brings the field being typed into back on screen, where it can take text.
    pub(super) fn reveal_reply(&self) {
        let Some(v) = self.detail.as_ref() else {
            return;
        };
        let ix = v.diff.rows.iter().position(|r| {
            matches!(r, DiffRow::ReviewThreadCard { thread, .. }
                if v.reply_focus.as_deref() == Some(&thread_key(thread)))
        });
        if let Some(ix) = ix {
            v.diff.list_state.scroll_to_reveal_item(ix);
        }
    }

    pub fn toggle_thread(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((pr, t)) = self.shown_thread(key) else {
            return;
        };
        let (pr_key, resolved) = (pr.key(), t.is_resolved);
        self.thread_ui_mut(&pr_key, key).toggle(resolved);
        self.blur_reply(key, cx);
        if let Some(v) = self.detail.as_ref() {
            v.diff.remeasure_thread(key);
        }
        cx.notify();
    }

    pub fn send_reply(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((pr, t)) = self.shown_thread(key) else {
            return;
        };
        let (pr, id) = (pr.clone(), t.id.clone());
        if id.is_empty() {
            return;
        }
        let Some(body) = self.thread_ui_mut(&pr.key(), key).start_send() else {
            return;
        };
        self.action_status = None;
        cx.notify();
        let key = key.to_string();
        if self.demo_mode {
            let reply = Comment {
                author: Some(Actor {
                    login: self.current_user.clone(),
                }),
                body,
                created_at: Some(Utc::now()),
                ..Default::default()
            };
            self.finish_reply(&pr, &id, &key, Ok((reply, false)), cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let thread_id = id.clone();
            let res = cx
                .background_executor()
                .spawn(async move { github::reply_to_thread(&thread_id, &body) })
                .await;
            let _ = this.update(cx, |app, cx| app.finish_reply(&pr, &id, &key, res, cx));
        })
        .detach();
    }

    fn finish_reply(
        &mut self,
        pr: &PR,
        id: &str,
        key: &str,
        res: anyhow::Result<(Comment, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.thread_ui_mut(&pr.key(), key).finish_send(res.is_ok());
        match res {
            Ok((reply, pending)) => {
                let n = pr.number;
                self.action_status = Some(if pending {
                    format!("Reply on PR #{n} is in your pending review, not published yet")
                } else {
                    format!("Replied on PR #{n}")
                });
                self.change_thread(pr, id, |t| t.add_reply(reply), cx);
            }
            Err(e) => self.action_status = Some(format!("Error: {e}")),
        }
        cx.notify();
    }

    pub fn set_thread_resolved(&mut self, key: &str, resolved: bool, cx: &mut Context<Self>) {
        let Some((pr, t)) = self.shown_thread(key) else {
            return;
        };
        let (pr, id) = (pr.clone(), t.id.clone());
        let ui = self.thread_ui_mut(&pr.key(), key);
        if id.is_empty() || ui.resolving {
            return;
        }
        ui.resolving = true;
        self.action_status = None;
        cx.notify();
        let key = key.to_string();
        if self.demo_mode {
            self.finish_resolve(&pr, &id, &key, resolved, Ok(()), cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let thread_id = id.clone();
            let res = cx
                .background_executor()
                .spawn(async move { github::set_thread_resolved(&thread_id, resolved) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.finish_resolve(&pr, &id, &key, resolved, res, cx)
            });
        })
        .detach();
    }

    fn finish_resolve(
        &mut self,
        pr: &PR,
        id: &str,
        key: &str,
        resolved: bool,
        res: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        self.thread_ui_mut(&pr.key(), key)
            .finish_resolve(res.is_ok());
        match res {
            Ok(()) => {
                self.blur_reply(key, cx);
                self.change_thread(pr, id, |t| t.is_resolved = resolved, cx);
            }
            Err(e) => self.action_status = Some(format!("Error: {e}")),
        }
        cx.notify();
    }

    /// Applies what GitHub accepted to every copy on screen, then asks it for the truth.
    fn change_thread(
        &mut self,
        pr: &PR,
        id: &str,
        change: impl FnOnce(&mut ReviewThread),
        cx: &mut Context<Self>,
    ) {
        let pr_key = pr.key();
        let open = self.detail.as_ref().filter(|v| v.pr.key() == pr_key);
        let Some(mut detail) = open
            .and_then(|v| v.detail.clone())
            .or_else(|| self.detail_cache.get(&pr_key).cloned())
        else {
            return;
        };
        let threads = &mut std::sync::Arc::make_mut(&mut detail).review_threads.nodes;
        let Some(t) = threads.iter_mut().find(|t| t.id == id) else {
            return;
        };
        change(t);
        let changed = t.clone();
        if let Some(cached) = self.detail_cache.get_mut(&pr_key) {
            *cached = detail.clone();
        }
        // So the next fetch is applied even if GitHub answers as it did before.
        if let Some(entry) = self.pr_cache.get_mut(&pr_key) {
            entry.detail_fp = 0;
        }
        if let Some(v) = self.detail.as_mut()
            && v.pr.key() == pr_key
        {
            v.detail = Some(detail);
            v.diff.replace_thread(&changed);
        }
        if !self.demo_mode {
            self.fetch_detail_async(pr.clone(), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_starts_collapsed_only_when_resolved() {
        let mut ui = ThreadUi::default();
        assert!(!ui.is_collapsed(false) && ui.is_collapsed(true));
        ui.toggle(false);
        assert!(ui.is_collapsed(false));
        ui.toggle(false);
        assert!(!ui.is_collapsed(false));

        // A click on a resolved thread opens it, and resolving folds it again.
        let mut ui = ThreadUi::default();
        ui.toggle(true);
        assert!(!ui.is_collapsed(true));
        ui.finish_resolve(false);
        assert!(!ui.is_collapsed(true));
        ui.finish_resolve(true);
        assert!(ui.is_collapsed(true) && !ui.is_collapsed(false));
    }

    #[test]
    fn a_failed_reply_keeps_its_text() {
        let mut ui = ThreadUi::default();
        ui.input.set_text("  \n ".into());
        assert_eq!(ui.start_send(), None);
        ui.input.set_text(" looks good ".into());
        assert_eq!(ui.start_send().as_deref(), Some("looks good"));
        // No second post while the first is out.
        assert_eq!(ui.start_send(), None);
        ui.finish_send(false);
        assert_eq!((ui.input.as_str(), ui.sending), (" looks good ", false));
        assert!(ui.start_send().is_some());
        ui.finish_send(true);
        assert_eq!((ui.input.as_str(), ui.sending), ("", false));
    }

    #[test]
    fn the_key_outlives_a_refetch_that_adds_the_id() {
        let old: ReviewThread = serde_json::from_value(serde_json::json!({
            "path": "a.rs", "line": 3, "originalLine": 3,
            "comments": {"nodes": [{"author": {"login": "max"}, "createdAt": "2026-12-01T10:00:00Z"}]},
        }))
        .unwrap();
        let mut new = old.clone();
        (new.id, new.line, new.is_resolved) = ("PRRT_1".into(), Some(5), true);
        new.add_reply(Comment::default());
        assert_eq!(thread_key(&old), thread_key(&new));
        // A refetch that already has the reply doesn't get it twice.
        new.add_reply(Comment::default());
        assert_eq!(new.comments.nodes.len(), 2);
    }
}
