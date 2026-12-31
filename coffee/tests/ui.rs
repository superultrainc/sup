//! The app in a hidden window: keys and clicks in, tree and pictures out. `SUP_SHOTS=dir` saves the pictures.

use std::time::Duration;

use coffee::{Cx, Driver, Entity, pt};
use sup_coffee::app::{Launch, PrTab, SupApp};

fn wait(d: &mut Driver, what: &str, ok: impl Fn(&mut Driver) -> bool) {
    for _ in 0..250 {
        d.settle();
        if ok(d) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("never happened: {what}\n{}", d.tree(None));
}

fn has(d: &mut Driver, s: &str) -> bool {
    d.tree(None).contains(s)
}

fn shot(d: &mut Driver, name: &str) {
    if let Some(dir) = std::env::var_os("SUP_SHOTS") {
        d.settle();
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        println!("{}", d.shot(path.to_str().unwrap()));
    }
}

fn main() {
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: nothing else is running yet. No test may reach a real token, cache or setting.
    unsafe {
        for name in ["cache", "config", "gh"] {
            std::fs::create_dir_all(tmp.path().join(name)).unwrap();
        }
        std::env::set_var("XDG_CACHE_HOME", tmp.path().join("cache"));
        std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config"));
        std::env::set_var("GH_CONFIG_DIR", tmp.path().join("gh"));
        std::env::set_var("GH_TOKEN", "sup-test-no-token");
        for (k, v) in [("SUP_THEME", "cinder-peak"), ("SUP_MATERIAL", "opaque")] {
            if std::env::var_os(k).is_none() {
                std::env::set_var(k, v);
            }
        }
    }
    std::mem::forget(tmp);
    coffee::run_test(
        |cx| {
            sup_coffee::open(Launch { demo: true, ..Default::default() }, 1360.0, 860.0, cx);
        },
        scenario,
    )
}

fn scenario(cx: &mut Cx) {
    if std::env::var_os("SUP_WIDTHS").is_some() {
        use sup_coffee::richtext::{Style, advance};
        for w in [400, 440, 470, 500, 510, 590, 600] {
            let s = |size: f32| Style::new(sup_coffee::fonts::ui(), size, coffee::Color::WHITE).weight(w);
            let t = advance("feat(imk): live text streaming + AX clipboard fallback guard", &s(13.5));
            println!("{w}: {t} {}", advance("Approved", &s(13.0)));
        }
        return;
    }
    let mut d = cx.driver(cx.windows()[0]);
    d.settle();
    shot(&mut d, "list");
    d.key("j");
    d.key("space");
    wait(&mut d, "preview", |d| d.anchor("preview").is_some());
    shot(&mut d, "preview");
    d.key("space");
    d.key("k");
    d.key("enter");
    wait(&mut d, "conversation", |d| d.anchor("conv").is_some());
    shot(&mut d, "conv");
    d.key("2");
    wait(&mut d, "files", |d| d.anchor("diff").is_some());
    std::thread::sleep(Duration::from_millis(300));
    shot(&mut d, "files");
    d.key("3");
    shot(&mut d, "commits");
    d.key("4");
    shot(&mut d, "checks");
    d.key("m");
    wait(&mut d, "merge dialog", |d| has(d, "Merge PR #"));
    shot(&mut d, "merge");
    d.key("escape");
    for (key, name, says) in [
        ("cmd-k", "palette", " commands"),
        ("shift-a", "confirm", "Approve PR #"),
        ("shift-m", "comment", "Comment on PR #"),
        ("r", "reviewers", "Request reviewers"),
        ("l", "labels", "Labels"),
        ("t", "themes", "Cobalt Foundry"),
        ("?", "help", "Keyboard Shortcuts"),
    ] {
        d.key(key);
        wait(&mut d, name, |d| has(d, says) || has(d, "Labels"));
        shot(&mut d, name);
        d.key("escape");
        d.settle();
        assert!(d.anchor("modal").is_none(), "{name} closed on escape");
    }
    println!("ok");
}

#[allow(dead_code)]
fn unused(_: Entity<SupApp>, _: PrTab) -> coffee::Point {
    pt(0.0, 0.0)
}
