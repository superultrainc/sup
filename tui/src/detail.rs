//! The PR view: header, tabs, scrolling panes, search, and its keys.

use std::cell::RefCell;
use std::collections::{HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use sup_core::diffparse::DiffFile;
use sup_core::images::find_images;
use sup_core::model::{PR, PrDetail, login};

use crate::ansi::{self, ellipsis, fit};
use crate::app::{App, BinarySizes, clip, commas};
use crate::checks;
use crate::diffview::{self, DiffRenderer, Layout};
use crate::picker::ReviewerPicker;
use crate::style::{bold, fg, idx, rgb, sty};
use crate::term::Key;
use crate::theme::theme;
use crate::ui;

/// Tab order; the diff comes right after the conversation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    Conversation = 0,
    Files = 1,
    Commits = 2,
    Checks = 3,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Conversation, Tab::Files, Tab::Commits, Tab::Checks];

    pub fn name(self) -> &'static str {
        ["Conversation", "Files changed", "Commits", "Checks"][self as usize]
    }

    fn step(self, by: usize) -> Tab {
        Tab::ALL[(self as usize + by) % 4]
    }
}

/// One scrollable tab. Lines are laid out on load, resize or a layout toggle,
/// never while drawing.
#[derive(Default)]
pub struct Pane {
    pub lines: Vec<String>,
    /// Where [ and ] jump to.
    pub marks: Vec<usize>,
    pub scroll: usize,
    /// Lowercased plain lines for search, built when first needed.
    plain: Option<Vec<String>>,
    dirty: bool,
}

impl Pane {
    pub fn set(&mut self, lines: Vec<String>, marks: Vec<usize>) {
        self.lines = lines;
        self.marks = marks;
        self.plain = None;
    }

    fn matches(&mut self, query: &str) -> Vec<usize> {
        let plain = self.plain.get_or_insert_with(|| {
            self.lines
                .iter()
                .map(|l| ansi::strip(l).to_lowercase())
                .collect()
        });
        let q = query.to_lowercase();
        (0..plain.len())
            .filter(|&i| plain[i].contains(&q))
            .collect()
    }

    fn jump(&mut self, marks: &[usize], forward: bool) {
        let at = self.scroll;
        if forward {
            if let Some(&m) = marks.iter().find(|&&m| m > at) {
                self.scroll = m;
            }
        } else {
            self.scroll = marks.iter().rev().find(|&&m| m < at).copied().unwrap_or(0);
        }
    }
}

/// `/` search over the active tab's lines.
struct Search {
    typing: bool,
    query: String,
    /// Scroll position when `/` was pressed, restored on cancel.
    origin: usize,
    matches: Vec<usize>,
    /// Index into `matches`.
    current: Option<usize>,
}

/// Rows kept above a match so it isn't pinned to the top edge.
const SEARCH_CONTEXT: usize = 2;
const SIDEBAR_WIDTH: usize = 34;
const TREE_WIDTH: usize = 40;
const FOOTER_HEIGHT: usize = 2;

/// The file tree's rows, each with the file it stands for, and what they were made from.
struct Tree {
    files: Arc<Vec<DiffFile>>,
    detail: Option<Arc<PrDetail>>,
    /// Current file, width and height.
    shape: (Option<usize>, usize, usize),
    rows: Rc<Vec<(String, Option<usize>)>>,
}

pub struct DetailView {
    pub pr: PR,
    pub detail: Option<Arc<PrDetail>>,
    pub loading: bool,
    pub err: Option<String>,
    pub tab: Tab,
    pub panes: [Pane; 4],
    /// The conversation's right column; it doesn't scroll.
    pub sidebar: Vec<String>,
    /// Where n and N jump to in the files tab.
    thread_marks: Vec<usize>,
    pub diff: Option<Arc<Vec<DiffFile>>>,
    pub diff_loading: bool,
    pub diff_err: Option<String>,
    /// Sizes of the diff's binary files.
    pub sizes: Arc<BinarySizes>,
    layout: Layout,
    wrap: bool,
    /// Overrides the default collapse rule, by path.
    collapsed: HashMap<String, bool>,
    pub width: usize,
    pub picker: Option<ReviewerPicker>,
    search: Option<Search>,
    /// Image evictions when the panes last drew images.
    pub kitty_gen: u64,
    /// Every frame of the files tab shows the tree, and most move nothing in it.
    tree: RefCell<Option<Tree>>,
}

impl DetailView {
    pub fn new(pr: PR) -> DetailView {
        DetailView {
            pr,
            detail: None,
            loading: true,
            err: None,
            tab: Tab::Conversation,
            panes: Default::default(),
            sidebar: Vec::new(),
            thread_marks: Vec::new(),
            diff: None,
            diff_loading: true,
            diff_err: None,
            sizes: Arc::default(),
            layout: Layout::Auto,
            wrap: true,
            collapsed: HashMap::new(),
            width: 0,
            picker: None,
            search: None,
            kitty_gen: crate::kitty::evictions(),
            tree: RefCell::default(),
        }
    }

    pub fn sidebar_width(&self) -> usize {
        if self.width >= 120 { SIDEBAR_WIDTH } else { 0 }
    }

    pub fn tree_width(&self) -> usize {
        let many = self.diff.as_ref().is_some_and(|d| d.len() > 1);
        if self.width >= 150 && many {
            TREE_WIDTH
        } else {
            0
        }
    }

    /// Width of a tab's scrolling column, after any side column.
    pub fn main_width(&self, tab: Tab) -> usize {
        let side = match tab {
            Tab::Conversation => self.sidebar_width(),
            Tab::Files => self.tree_width(),
            _ => 0,
        };
        if side > 0 {
            self.width - side - 1
        } else {
            self.width
        }
    }

    pub fn pane(&mut self) -> &mut Pane {
        &mut self.panes[self.tab as usize]
    }

    fn pane_ref(&self) -> &Pane {
        &self.panes[self.tab as usize]
    }

    pub fn body_height(&self, term_height: usize) -> usize {
        term_height
            .saturating_sub(self.header_height() + FOOTER_HEIGHT)
            .max(3)
    }

    /// The scroll position that puts the last line at the bottom.
    fn text_end(&self, term_height: usize) -> usize {
        let lines = self.pane_ref().lines.len();
        lines.saturating_sub(self.body_height(term_height))
    }

    fn max_scroll(&self, term_height: usize) -> usize {
        let end = self.text_end(term_height);
        match (self.tab, self.pane_ref().marks.last()) {
            // Lets the last files reach the top, so jumping to them highlights them in the tree.
            (Tab::Files, Some(&last)) => end.max(last),
            _ => end,
        }
    }

    pub fn clamp_scroll(&mut self, term_height: usize) {
        let max = self.max_scroll(term_height);
        let p = self.pane();
        p.scroll = p.scroll.min(max);
    }

    fn scroll_by(&mut self, by: isize, term_height: usize) {
        let p = self.pane();
        p.scroll = p.scroll.saturating_add_signed(by);
        self.clamp_scroll(term_height);
    }

    // --- rendering into panes ---

    /// Marks tabs for a new layout. Only the one on screen is redone right
    /// away, so resizes and updates stay cheap.
    fn invalidate(&mut self, tabs: &[Tab]) {
        for t in tabs {
            self.panes[*t as usize].dirty = true;
        }
    }

    pub fn invalidate_all(&mut self) {
        self.invalidate(&Tab::ALL);
    }

    /// Lays everything out for a new width.
    pub fn rebuild(&mut self, width: usize) {
        // Cards need room for their borders.
        self.width = width.max(40);
        self.invalidate_all();
        self.ensure();
    }

    /// Lays out the visible tab if it's stale.
    pub fn ensure(&mut self) {
        if !std::mem::take(&mut self.pane().dirty) {
            return;
        }
        self.width = self.width.max(40);
        match self.tab {
            Tab::Conversation => self.rebuild_conversation(),
            Tab::Files => self.rebuild_files(),
            Tab::Commits => {
                let w = self.main_width(Tab::Commits) - 2;
                let (lines, marks) = checks::commits_tab(self.detail.as_deref(), w);
                self.pane().set(lines, marks);
            }
            Tab::Checks => {
                let w = self.main_width(Tab::Checks) - 2;
                let (lines, marks) = checks::checks_tab(self.detail.as_deref(), w);
                self.pane().set(lines, marks);
            }
        }
        self.refresh_search();
    }

    fn rebuild_files(&mut self) {
        let Some(diff) = self.diff.clone() else {
            self.pane().set(Vec::new(), Vec::new());
            self.thread_marks.clear();
            return;
        };
        let at = self.current_file();
        let threads = match &self.detail {
            Some(d) => &d.review_threads.nodes[..],
            None => &[],
        };
        let width = self.main_width(Tab::Files) - 2;
        let mut r = DiffRenderer::new(width, self.layout.split(width + 2), self.wrap);
        r.collapsed = Some(&self.collapsed);
        r.summary = self.tree_width() == 0;
        r.threads = threads;
        r.sizes = Some(&self.sizes);
        r.render(&diff);
        let (lines, marks) = (r.lines, r.file_marks);
        self.thread_marks = r.thread_marks;
        let p = &mut self.panes[Tab::Files as usize];
        p.set(lines, marks);
        // Stay on the same file when the layout changes under it.
        if let Some(&m) = at.and_then(|i| p.marks.get(i)) {
            p.scroll = m;
        }
    }

    pub fn set_diff(&mut self, files: Arc<Vec<DiffFile>>) {
        self.diff = Some(files);
        self.invalidate(&[Tab::Files]);
    }

    pub fn set_sizes(&mut self, sizes: Arc<BinarySizes>) {
        self.sizes = sizes;
        self.invalidate(&[Tab::Files]);
    }

    /// Swaps in new PR data. The diff is the expensive pane, so it's redone
    /// only when the review threads it shows changed.
    pub fn apply_detail(&mut self, d: Arc<PrDetail>) {
        let threads_changed = self
            .detail
            .as_ref()
            .is_none_or(|old| threads_hash(old) != threads_hash(&d));
        self.detail = Some(d);
        self.invalidate(&[Tab::Conversation, Tab::Commits, Tab::Checks]);
        if threads_changed {
            self.invalidate(&[Tab::Files]);
        }
        self.ensure();
    }

    /// Redoes the panes that can show newly loaded images.
    pub fn invalidate_images(&mut self) {
        let Some(d) = &self.detail else { return };
        let in_threads = d
            .review_threads
            .nodes
            .iter()
            .flat_map(|t| &t.comments.nodes)
            .any(|c| !find_images(&c.body).is_empty());
        self.invalidate(&[Tab::Conversation]);
        if in_threads {
            self.invalidate(&[Tab::Files]);
        }
        self.ensure();
    }

    /// The file at the top of the files pane.
    fn current_file(&self) -> Option<usize> {
        let p = &self.panes[Tab::Files as usize];
        p.marks.iter().rposition(|&m| m <= p.scroll + 1)
    }

    fn toggle_collapsed(&mut self) {
        let (Some(i), Some(diff)) = (self.current_file(), &self.diff) else {
            return;
        };
        let Some(f) = diff.get(i) else { return };
        let now = diffview::is_collapsed(Some(&self.collapsed), f);
        self.collapsed.insert(f.path().to_string(), !now);
        self.invalidate(&[Tab::Files]);
    }

    // --- search ---

    /// Finds matches again after a rebuild or tab change.
    fn refresh_search(&mut self) {
        let i = self.tab as usize;
        if let Some(s) = &mut self.search
            && !s.query.is_empty()
        {
            s.matches = self.panes[i].matches(&s.query);
            s.current = None;
        }
    }

    /// Goes to match `pick`, leaving a little context above it.
    fn go_to_match(&mut self, pick: usize, term_height: usize) {
        let Some(s) = &mut self.search else { return };
        let Some(&line) = s.matches.get(pick) else {
            return;
        };
        s.current = Some(pick);
        self.pane().scroll = line.saturating_sub(SEARCH_CONTEXT);
        self.clamp_scroll(term_height);
    }

    /// The next or previous match, wrapping; the first step starts from the
    /// top of the screen.
    fn step_match(&mut self, forward: bool, term_height: usize) {
        let from = self.pane_ref().scroll;
        let Some(s) = &self.search else { return };
        let n = s.matches.len();
        if n == 0 {
            return;
        }
        let pick = match (s.current, forward) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => s.matches.iter().position(|&m| m >= from).unwrap_or(0),
            (None, false) => s.matches.iter().rposition(|&m| m < from).unwrap_or(n - 1),
        };
        self.go_to_match(pick, term_height);
    }

    fn current_match_line(&self) -> Option<usize> {
        let s = self.search.as_ref()?;
        s.matches.get(s.current?).copied()
    }

    pub fn typing_search(&self) -> bool {
        self.search.as_ref().is_some_and(|s| s.typing)
    }

    fn handle_search_key(&mut self, key: &Key, term_height: usize) {
        let Some(s) = &mut self.search else { return };
        let origin = s.origin;
        match key.name.as_str() {
            "esc" => {
                self.search = None;
                self.pane().scroll = origin;
                return;
            }
            "enter" => {
                s.typing = false;
                if s.query.is_empty() {
                    self.search = None;
                }
                return;
            }
            "ctrl+u" => s.query.clear(),
            "backspace" | "ctrl+h" => {
                s.query.pop();
            }
            _ => match key.line_text() {
                Some(t) => s.query.push_str(&t),
                None => return,
            },
        }
        s.matches.clear();
        s.current = None;
        let empty = s.query.is_empty();
        // Follow the first match from where the search started.
        self.pane().scroll = origin;
        if !empty {
            self.refresh_search();
            self.step_match(true, term_height);
        }
    }

    fn search_status(&self) -> Option<String> {
        let s = self.search.as_ref()?;
        let count = match (s.matches.len(), s.current) {
            (0, _) => "no matches".to_string(),
            (n, None) => format!("-/{n}"),
            (n, Some(i)) => format!("{}/{n}", i + 1),
        };
        let accent = ui::yellow_bold();
        Some(if s.typing {
            accent.render(&format!(" /{}█", s.query)) + &ui::muted().render(&format!("  {count}"))
        } else {
            accent.render(&format!(" /{}", s.query))
                + &ui::muted().render(&format!("  {count} · n/N next · esc clear"))
        })
    }

    // --- header ---

    fn title(&self) -> &str {
        self.detail.as_ref().map_or(&self.pr.title, |d| &d.title)
    }

    /// Splits a title too long for one line (beside the number and repo) in two;
    /// the second line keeps those.
    fn title_lines(&self) -> (String, Option<String>) {
        let title = self.title();
        let w = self.width.saturating_sub(1);
        let side = format!("#{}", self.pr.number).len() + ansi::width(&self.pr.slug()) + 5;
        if ansi::width(title) + side > w {
            let words: Vec<&str> = title.split_whitespace().collect();
            for i in (1..words.len()).rev() {
                let head = words[..i].join(" ");
                if ansi::width(&head) + 2 <= w {
                    return (head, Some(words[i..].join(" ")));
                }
            }
        }
        (title.to_string(), None)
    }

    /// Title, state line, tabs and rule.
    pub fn header_height(&self) -> usize {
        if self.title_lines().1.is_some() { 5 } else { 4 }
    }

    fn tab_counts(&self) -> [usize; 4] {
        let mut c = [0; 4];
        if let Some(d) = &self.detail {
            let reviews = d.reviews.nodes.iter();
            c = [
                d.comments.nodes.len()
                    + d.review_threads.nodes.len()
                    + reviews
                        .filter(|r| !sup_core::images::clean_body(&r.body).is_empty())
                        .count(),
                d.changed_files.max(0) as usize,
                d.commits.total_count.max(0) as usize,
                d.checks().len(),
            ];
        }
        if let Some(diff) = &self.diff {
            c[1] = diff.len();
        }
        c
    }

    /// The tab at column `x` of the tab row, laid out as in `header`.
    pub fn tab_at(&self, x: usize) -> Option<Tab> {
        let mut start = 1;
        for (t, n) in Tab::ALL.into_iter().zip(self.tab_counts()) {
            let w = t.name().len() + n.to_string().len() + 3;
            if (start..start + w).contains(&x) {
                return Some(t);
            }
            start += w + 3;
        }
        None
    }

    fn header(&self, width: usize) -> Vec<String> {
        let th = theme();
        let w = width.saturating_sub(1);
        let (text, muted) = (ui::text(), ui::muted());
        let title_style = bold(idx(15));
        let slug = muted.render(&self.pr.slug());
        let num = format!("#{}", self.pr.number);
        let room = w.saturating_sub(num.len() + ansi::width(&slug) + 5).max(10);
        let last_line = |t: &str| {
            let left = format!(
                " {} {}",
                title_style.render(&ellipsis(t, room)),
                muted.render(&num)
            );
            ui::right_align(&left, &slug, w)
        };
        let mut out = match self.title_lines() {
            (first, Some(rest)) => {
                vec![format!(" {}", title_style.render(&first)), last_line(&rest)]
            }
            (title, None) => vec![last_line(&title)],
        };

        let branch = |name: &str| ui::chip(name, th.branch_fg, th.branch_bg);
        let d = self.detail.as_deref();
        let author = d.map_or(self.pr.author_login(), |d| login(&d.author));
        let who = format!(
            " {}  {}",
            state_pill(&self.pr, d),
            ui::text_bold().render(author)
        );
        out.push(fit(
            &match d {
                Some(d) => format!(
                    "{who}{}{}{}{}{}{}",
                    muted.render(if d.state == "MERGED" {
                        " merged "
                    } else {
                        " wants to merge "
                    }),
                    text.render(&crate::app::plural(
                        d.commits.total_count.max(0) as usize,
                        "commit"
                    )),
                    muted.render(" into "),
                    branch(&d.base_ref_name),
                    muted.render(" from "),
                    branch(&d.head_ref_name)
                ),
                None => format!(
                    "{who}{}{}",
                    muted.render(" wants to merge from "),
                    branch(&self.pr.head_ref_name)
                ),
            },
            w,
        ));

        // The active tab is underlined in the rule below, like GitHub.
        let divider = fg(th.divider);
        let (mut tabs, mut rule) = (" ".to_string(), " ".to_string());
        for (t, n) in Tab::ALL.into_iter().zip(self.tab_counts()) {
            let on = t == self.tab;
            let style = if on { ui::text_bold() } else { muted };
            let seg = format!(
                "{} {}",
                style.render(t.name()),
                ui::chip(&n.to_string(), th.text, th.chip_bg)
            );
            let seg_w = ansi::width(&seg);
            if t != Tab::Conversation {
                tabs += "   ";
                divider.push(&mut rule, "───");
            }
            tabs += &seg;
            if on {
                fg(th.accent).push(&mut rule, &"━".repeat(seg_w));
            } else {
                divider.push(&mut rule, &"─".repeat(seg_w));
            }
        }
        let (adds, dels) = d.map_or((self.pr.additions, self.pr.deletions), |d| {
            (d.additions, d.deletions)
        });
        let stats = format!(
            "{} {} {} ",
            ui::green().render(&format!("+{}", commas(adds))),
            ui::red().render(&format!("−{}", commas(dels))),
            diff_boxes(adds, dels)
        );
        out.push(ui::right_align(&tabs, &stats, w));
        let rest = w.saturating_sub(ansi::width(&rule));
        divider.push(&mut rule, &"─".repeat(rest));
        out.push(rule);
        out
    }

    /// The visible part of the active pane with its side column.
    fn pane_rows(&self, height: usize) -> Vec<String> {
        let p = self.pane_ref();
        let mut visible: Vec<String> = p
            .lines
            .iter()
            .skip(p.scroll)
            .take(height)
            .cloned()
            .collect();
        // Lines start with a one-space margin; the current match takes it over.
        if let Some(line) = self
            .current_match_line()
            .and_then(|l| l.checked_sub(p.scroll))
            .and_then(|i| visible.get_mut(i))
            && line.starts_with(' ')
        {
            line.replace_range(..1, &bold(theme().accent).render("▶"));
        }
        let blank = String::new();
        match self.tab {
            Tab::Conversation if self.sidebar_width() > 0 => (0..height)
                .map(|i| {
                    format!(
                        "{} {}",
                        fit(
                            visible.get(i).unwrap_or(&blank),
                            self.main_width(Tab::Conversation)
                        ),
                        self.sidebar.get(i).unwrap_or(&blank)
                    )
                })
                .collect(),
            Tab::Files if self.tree_width() > 0 => {
                let tree = self.tree(height);
                (0..height)
                    .map(|i| {
                        format!(
                            "{} {}",
                            fit(tree.get(i).map_or("", |r| &r.0), self.tree_width()),
                            visible.get(i).unwrap_or(&blank)
                        )
                    })
                    .collect()
            }
            _ => visible,
        }
    }

    fn tree(&self, height: usize) -> Rc<Vec<(String, Option<usize>)>> {
        let Some(files) = &self.diff else {
            return Rc::default();
        };
        let shape = (self.current_file(), self.tree_width(), height);
        let mut kept = self.tree.borrow_mut();
        if let Some(t) = &*kept
            && t.shape == shape
            && Arc::ptr_eq(&t.files, files)
            && t.detail.as_ref().map(Arc::as_ptr) == self.detail.as_ref().map(Arc::as_ptr)
        {
            return t.rows.clone();
        }
        let (current, width, height) = shape;
        let detail = self.detail.as_deref();
        let rows = Rc::new(diffview::file_tree(files, current, detail, width, height));
        *kept = Some(Tree {
            files: files.clone(),
            detail: self.detail.clone(),
            shape,
            rows: rows.clone(),
        });
        rows
    }

    /// Jumps the diff to the file on row `row` of the tree.
    pub fn click_tree(&mut self, row: usize, term_height: usize) {
        let height = self.body_height(term_height);
        if let Some(&(_, Some(file))) = self.tree(height).get(row) {
            let p = &mut self.panes[Tab::Files as usize];
            if let Some(&m) = p.marks.get(file) {
                p.scroll = m;
            }
        }
    }

    /// Header and body, without the footer.
    pub fn rows(&self, width: usize, height: usize, spinner: &str) -> Vec<String> {
        let mut out = self.header(width);
        let body = self.body_height(height);
        let (missing, err, what) = match self.tab {
            Tab::Files => (self.diff.is_none(), &self.diff_err, "diff"),
            _ => (self.detail.is_none(), &self.err, "PR"),
        };
        let mut rows = if missing {
            vec![
                String::new(),
                match err {
                    Some(e) => ui::red()
                        .render(&ellipsis(&format!("  Error: {e}"), width.saturating_sub(1))),
                    None => ui::orange().render(&format!("  {spinner} Loading {what}...")),
                },
            ]
        } else {
            self.pane_rows(body)
        };
        rows.resize(body, String::new());
        out.append(&mut rows);
        out
    }
}

/// Identifies what the diff pane shows from review threads.
fn threads_hash(d: &PrDetail) -> u64 {
    let mut h = DefaultHasher::new();
    for t in &d.review_threads.nodes {
        (&t.path, t.line, t.original_line, &t.diff_side).hash(&mut h);
        (t.is_resolved, t.is_outdated).hash(&mut h);
        for c in &t.comments.nodes {
            (login(&c.author), &c.body).hash(&mut h);
        }
        0xffu8.hash(&mut h);
    }
    h.finish()
}

/// Open, Draft, Merged or Closed.
fn state_pill(pr: &PR, d: Option<&PrDetail>) -> String {
    let (state, draft) = d.map_or(("OPEN", pr.is_draft), |d| (d.state.as_str(), d.is_draft));
    let (label, bg) = match state {
        "MERGED" => ("Merged", rgb(0x8957e5)),
        "CLOSED" => ("Closed", rgb(0xda3633)),
        _ if draft => ("Draft", rgb(0x6e7681)),
        _ => ("Open", rgb(0x238636)),
    };
    sty(rgb(0xffffff), bg, true, false).render(&format!(" {label} "))
}

/// GitHub's five-square additions/deletions bar.
fn diff_boxes(adds: i64, dels: i64) -> String {
    let (adds, dels) = (adds.clamp(0, 1 << 40), dels.clamp(0, 1 << 40));
    let total = adds + dels;
    if total == 0 {
        return ui::muted().render("■■■■■");
    }
    let green = ((adds * 5 + total / 2) / total) as usize;
    fg(theme().add_bar).render(&"■".repeat(green))
        + &fg(theme().del_bar).render(&"■".repeat(5 - green))
}

impl App {
    pub fn handle_detail_key(&mut self, key: Key) {
        let height = self.height;
        let Some(v) = &mut self.detail else { return };
        if v.typing_search() {
            return v.handle_search_key(&key, height);
        }
        let page = v.body_height(height) as isize;
        match key.name.as_str() {
            // An active search clears first; only then does esc leave the view.
            "esc" if v.search.is_some() => v.search = None,
            "esc" | "q" | "backspace" | "left" => {
                self.detail = None;
                self.status.clear();
                self.schedule_prefetch();
            }
            "?" => self.open_help(),
            "/" => {
                let origin = v.pane().scroll;
                v.search = Some(Search {
                    typing: true,
                    query: String::new(),
                    origin,
                    matches: Vec::new(),
                    current: None,
                });
            }
            "tab" => self.set_tab(self.tab().step(1)),
            "shift+tab" => self.set_tab(self.tab().step(3)),
            "1" => self.set_tab(Tab::Conversation),
            "2" | "d" => self.set_tab(Tab::Files),
            "3" => self.set_tab(Tab::Commits),
            "4" => self.set_tab(Tab::Checks),
            "j" | "down" => v.scroll_by(1, height),
            "k" | "up" => v.scroll_by(-1, height),
            "ctrl+d" => v.scroll_by(page / 2, height),
            "ctrl+u" => v.scroll_by(-page / 2, height),
            "ctrl+f" | " " | "pgdown" => v.scroll_by(page, height),
            "ctrl+b" | "pgup" => v.scroll_by(-page, height),
            "g" | "home" => v.pane().scroll = 0,
            "G" | "end" => {
                let end = v.pane().lines.len();
                v.pane().scroll = end.saturating_sub(page as usize);
            }
            "]" | "[" => {
                let p = v.pane();
                let marks = p.marks.clone();
                p.jump(&marks, key.name == "]");
            }
            // n and N follow matches while a search is active, else review threads.
            "n" | "N" if v.search.is_some() => v.step_match(key.name == "n", height),
            "n" | "N" if v.tab == Tab::Files => {
                let marks = v.thread_marks.clone();
                v.pane().jump(&marks, key.name == "n");
            }
            "s" if v.tab == Tab::Files => {
                v.layout = v.layout.next();
                v.invalidate(&[Tab::Files]);
            }
            "w" if v.tab == Tab::Files => {
                v.wrap = !v.wrap;
                v.invalidate(&[Tab::Files]);
            }
            "x" if v.tab == Tab::Files => v.toggle_collapsed(),
            "r" => self.open_picker(),
            "R" => {
                self.status.clear();
                self.refresh_open_pr();
            }
            "i" => self.open_gallery(),
            _ => self.handle_action_key(&key),
        }
    }

    fn tab(&self) -> Tab {
        self.detail.as_ref().map_or(Tab::Conversation, |v| v.tab)
    }

    pub fn set_tab(&mut self, tab: Tab) {
        if let Some(v) = &mut self.detail {
            v.tab = tab;
            v.ensure();
            v.refresh_search();
        }
    }

    pub fn detail_view(&self) -> Vec<String> {
        let Some(v) = &self.detail else {
            return Vec::new();
        };
        let mut out = v.rows(self.width, self.height, self.spinner_frame());
        let merging = self.merging_text();
        out.push(if let Some(s) = v.search_status() {
            s
        } else if !self.status.is_empty() {
            format!(
                " {}",
                ui::banner(&clip(&self.status, self.width.saturating_sub(4)))
            )
        } else if !merging.is_empty() {
            ui::orange().render(&format!(" {merging}"))
        } else if let (Some(e), Some(_)) = (&v.err, &v.detail) {
            ui::red().render(&format!(" Reload failed: {e}"))
        } else {
            String::new()
        });
        let place = match v.text_end(self.height) {
            0 => "all".to_string(),
            max => format!("{}%", (v.pane_ref().scroll * 100 / max).min(100)),
        };
        let help = if v.typing_search() {
            " type to search · enter keep · esc cancel"
        } else {
            " ctrl+k commands · / search · tab next tab · esc back · ? help"
        };
        let w = self.width.saturating_sub(1).max(20);
        out.push(ui::meta().render(&clip(&format!("{help}  {place}"), w)));
        out
    }
}
