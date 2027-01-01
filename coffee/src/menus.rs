//! The menu bar and the menus that pop up.

use coffee::*;

use crate::app::{Act, Confirm, PrTab, SupApp, Write};
use crate::fonts::FontTarget;
use crate::modals::allowed_merge_methods;
use crate::open_in::OpenIn;
use crate::sort::SortColumn;

pub fn install(app: &Entity<SupApp>, cx: &mut Cx) {
    let item = |m: Menu, title: &str, chord: &str, act: Act| {
        m.item(title, chord, app, move |this: &mut SupApp, _, cx| {
            this.run(act.clone(), cx)
        })
    };
    let on_pr = |m: Menu| m.enabled(app, |this: &SupApp| this.current_pr().is_some());
    let sup = Menu::app();
    let sup = item(sup.separator(), "Command Palette…", "cmd-k", Act::Palette);
    let sup = item(sup, "Switch Theme…", "cmd-,", Act::Themes);
    let sup = item(sup, "Check for Updates…", "", Act::Releases);

    let file = item(Menu::new("File"), "Refresh", "cmd-r", Act::Refresh);
    let file = on_pr(item(file, "Open in Browser", "shift-cmd-o", Act::Browser));
    let file = on_pr(item(file, "Copy Link", "shift-cmd-c", Act::CopyLink)).separator();
    let file = file.standard("Close", "cmd-w", "performClose:");

    let mut view = Menu::new("View");
    for (i, tab) in PrTab::ALL.into_iter().enumerate() {
        view = item(view, tab.label(), &format!("cmd-{}", i + 1), Act::Tab(tab));
        view = view.enabled(app, |this: &SupApp| this.open().is_some());
        view = view.checked(app, move |this: &SupApp| {
            this.open().is_some_and(|v| v.tab == tab)
        });
    }
    view = item(view.separator(), "Toggle Preview", "", Act::TogglePreview);
    view = view.checked(app, |this: &SupApp| this.preview);
    view = item(view, "Find", "cmd-f", Act::Search);
    let mut sort = Menu::new("Sort By");
    for c in SortColumn::ALL {
        let name = c.name();
        let title = name[..1].to_uppercase() + &name[1..];
        sort = item(sort, &title, "", Act::SortBy(c))
            .checked(app, move |this: &SupApp| this.sort.by == c);
    }
    view = view.submenu(sort).separator();
    view = item(view, "Code Font…", "", Act::Fonts(FontTarget::Code));
    view = item(view, "Interface Font…", "", Act::Fonts(FontTarget::Ui))
        .separator()
        .enter_full_screen();

    let mut pr = Menu::new("Pull Request");
    for (title, act) in [
        ("Merge…", Act::Merge),
        ("Approve…", Act::Ask(Confirm::Approve)),
        ("Request Changes…", Act::Write(Write::RequestChanges)),
        ("Comment…", Act::Write(Write::Comment)),
        ("Edit Reviewers…", Act::EditReviewers),
        ("Edit Labels…", Act::EditLabels),
        ("Check Out Locally", Act::Checkout),
        ("Close Pull Request…", Act::Ask(Confirm::Close)),
    ] {
        pr = on_pr(item(pr, title, "", act));
    }
    let help = item(Menu::new("Help"), "Keyboard Shortcuts", "", Act::Help);
    let help = item(help, "Send Feedback…", "", Act::Feedback);
    let help = item(help, "Open GitHub Links in Sup…", "", Act::Extension);
    let credit = Act::Url("https://instant.coffee".into());
    let help = item(help.separator(), "Made with Coffee", "", credit).help_search();
    cx.menus(vec![
        sup,
        file,
        Menu::edit(),
        view,
        pr,
        Menu::window(),
        help,
    ]);
}

fn row(m: Menu, title: &str, act: Act) -> Menu {
    m.action(title, move |this: &mut SupApp, _, cx| {
        this.run(act.clone(), cx)
    })
}

impl SupApp {
    /// The right-click menu of the PR the cursor is on.
    pub fn pr_menu(&mut self, cx: &mut Cx) {
        let Some(pr) = self.current_pr() else { return };
        let mut m = row(Menu::new(""), "Open", Act::OpenPr(PrTab::Conversation));
        m = row(m, "Open Diff", Act::OpenPr(PrTab::Files)).separator();
        m = row(m, "Open in Browser", Act::Browser);
        for &to in OpenIn::installed() {
            m = row(m, &format!("Open in {}", to.name()), Act::OpenIn(Some(to)));
        }
        m = row(m, "Check Out Locally", Act::Checkout).separator();
        m = row(m, "Merge…", Act::Merge);
        m = row(m, "Approve…", Act::Ask(Confirm::Approve)).separator();
        m = row(m, "Copy Link", Act::CopyLink);
        m = row(
            m,
            "Copy Title",
            Act::Copy(pr.title.clone(), "Copied PR title"),
        );
        m = row(
            m,
            "Copy Branch Name",
            Act::Copy(pr.head_ref_name.clone(), "Copied branch name"),
        );
        cx.context_menu(m);
    }

    pub fn open_in_menu(&mut self, cx: &mut Cx) {
        let mut m = Menu::new("");
        for &to in OpenIn::installed() {
            m = row(m, &format!("Open in {}", to.name()), Act::OpenIn(Some(to)));
        }
        cx.context_menu(row(m.separator(), "Check Out Locally", Act::Checkout));
    }

    pub fn merge_menu(&mut self, cx: &mut Cx) {
        let Some(d) = self.open().and_then(|v| v.detail.clone()) else {
            return;
        };
        let mut m = Menu::new("");
        for method in allowed_merge_methods(&d) {
            m = row(m, method.label, Act::MergeWith(method.id));
        }
        if let Some(at) = cx.anchor("merge-pill") {
            cx.pop_up_menu(m, Rect::new(at.x, at.y + 4.0, at.w, at.h), None);
        }
    }
}
