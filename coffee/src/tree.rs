//! The Files tab's tree. A view of its own, so following the scroll redraws the tree and not the diff.

use std::rc::Rc;
use std::sync::Arc;

use coffee::*;

use crate::app::{Act, SupApp, reveal, theme};
use crate::diff::{DiffState, status_mark};
use crate::diffparse::DiffFile;

const ROW: f32 = 30.0;

pub enum TreeRow {
    Dir(String),
    File {
        file: usize,
        name: String,
        threads: usize,
    },
}

pub struct Tree {
    app: Entity<SupApp>,
    files: Arc<Vec<DiffFile>>,
    rows: Rc<Vec<TreeRow>>,
    look: String,
    /// The file shown as current.
    pub on: usize,
}

impl Tree {
    pub fn new(app: Entity<SupApp>) -> Self {
        Self {
            app,
            files: Arc::default(),
            rows: Rc::default(),
            look: String::new(),
            on: 0,
        }
    }

    /// Takes what the page is showing. Says whether that changed the tree.
    pub fn show(&mut self, d: &DiffState, look: String, cx: &mut Cx) -> bool {
        let same = Rc::ptr_eq(&self.rows, &d.tree) && self.look == look;
        if !same {
            (self.files, self.rows, self.look) = (d.files.clone(), d.tree.clone(), look);
        }
        let on = d.file_at(cx.scroll_offset("diff").y + 1.0);
        self.mark(on, cx) || !same
    }

    fn mark(&mut self, on: usize, cx: &mut Cx) -> bool {
        if std::mem::replace(&mut self.on, on) == on {
            return false;
        }
        let at = |r: &TreeRow| matches!(r, TreeRow::File { file, .. } if *file == on);
        if let Some(i) = self.rows.iter().position(at) {
            reveal(cx, "tree", i as f32 * ROW, ROW);
        }
        true
    }

    /// The diff scrolled. Says whether it reached another file.
    pub fn follow(&mut self, cx: &mut Cx) -> bool {
        let y = cx.scroll_offset("diff").y;
        let Some(v) = self.app.read(cx).open() else {
            return false;
        };
        v.diff.following.set(false);
        let on = v.diff.file_at(y + 1.0);
        self.mark(on, cx)
    }

    fn row(&self, i: usize) -> Node {
        let t = theme();
        let n = row().w_full().h(ROW).px(24).gap(7).items_center();
        let (file, name, threads) = match self.rows.get(i) {
            Some(TreeRow::Dir(dir)) => {
                return n.child(
                    text(dir)
                        .size(11.5)
                        .color(t.muted)
                        .truncate()
                        .shrink(1.0)
                        .min_w(0)
                        .tooltip(dir),
                );
            }
            Some(TreeRow::File {
                file,
                name,
                threads,
            }) => (*file, name, *threads),
            None => return n,
        };
        let f = &self.files[file];
        let (letter, c) = status_mark(f);
        let code = crate::fonts::code();
        let on = file == self.on;
        let n = n
            .pr(12)
            .when(on, |n| n.bg(t.row_selected))
            .child(
                text(letter)
                    .size(10)
                    .weight(700)
                    .font(code)
                    .color(c)
                    .lines(1),
            )
            .child(
                text(name)
                    .size(12)
                    .color(if on { t.text_bright } else { t.text_secondary })
                    .truncate()
                    .grow()
                    .min_w(0),
            );
        let n = if threads > 0 {
            n.child(
                row()
                    .gap(2)
                    .items_center()
                    .child(symbol("bubble").size(9).color(t.muted))
                    .child(text(threads).size(10.5).color(t.muted).lines(1)),
            )
        } else {
            n
        };
        let n = n
            .child((f.additions > 0).then(|| {
                text(format!("+{}", f.additions))
                    .size(10.5)
                    .font(code)
                    .color(t.green_bright)
                    .lines(1)
            }))
            .child((f.deletions > 0).then(|| {
                text(format!("−{}", f.deletions))
                    .size(10.5)
                    .font(code)
                    .color(t.red_bright)
                    .lines(1)
            }));
        let app = self.app;
        n.cursor(Cursor::Pointer)
            .on_click(move |_: &mut Self, _, cx| {
                app.update(cx, |a, cx| a.run(Act::JumpFile(file), cx));
            })
            .hover(move |n| n.bg(t.surface_hover))
    }
}

impl View for Tree {
    fn render(&mut self, _: &mut Cx) -> Node {
        let t = theme();
        let title = text("FILES")
            .size(10.5)
            .weight(600)
            .tracking(0.4)
            .color(t.muted);
        col()
            .size_full()
            .child(row().h(36).px(24).items_center().child(title))
            .child(
                list(self.rows.len())
                    .key("tree")
                    .w_full()
                    .grow()
                    .item_height(ROW)
                    .item(|this: &Self, i| this.row(i)),
            )
    }
}
