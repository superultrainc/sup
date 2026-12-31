//! Draws every `.html` in `SUP_BODIES` as a PR's description, to hold beside a browser's. It asks the
//! network for their pictures, with no token. Skipped unless both that and `SUP_SHOTS` are set.

use std::path::PathBuf;
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{class, msg_send};
use sup_coffee::app::Launch;
use sup_coffee::images::ImageState;

/// WebKit answers on the main run loop, which the driver never runs.
fn turn() {
    // SAFETY: documented Foundation calls on the main thread.
    unsafe {
        let run: Retained<NSObject> = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Retained<NSObject> =
            msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.02f64];
        let _: () = msg_send![&run, runUntilDate: &*until];
    }
}

fn main() {
    let dir = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let (Some(from), Some(to)) = (dir("SUP_BODIES"), dir("SUP_SHOTS")) else {
        return println!("skipped: SUP_BODIES is not set");
    };
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: nothing else is running yet. No test may reach a real token, cache or setting.
    unsafe {
        for (k, v) in [
            ("GH_TOKEN", "sup-test-no-token"),
            ("SUP_THEME", "cinder-peak"),
            ("SUP_MATERIAL", "opaque"),
        ] {
            std::env::set_var(k, v);
        }
        for k in ["XDG_CACHE_HOME", "XDG_CONFIG_HOME", "GH_CONFIG_DIR"] {
            std::env::set_var(k, tmp.path());
        }
    }
    // With `SUP_PLAY`, moving pictures move, and each body is drawn again a second later.
    let play = std::env::var_os("SUP_PLAY").is_some();
    sup_coffee::widgets::STILL.store(!play, std::sync::atomic::Ordering::Relaxed);
    let launch = Launch {
        demo: true,
        ..Default::default()
    };
    let slot = std::rc::Rc::new(std::cell::Cell::new(None));
    let set = slot.clone();
    coffee::run_test(
        move |cx| set.set(Some(sup_coffee::open(launch, 1360.0, 2600.0, cx))),
        move |cx| {
            let app = slot.get().unwrap();
            let mut files: Vec<PathBuf> = std::fs::read_dir(&from)
                .unwrap()
                .map(|f| f.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == "html"))
                .collect();
            files.sort();
            let mut d = cx.driver(cx.windows()[0]);
            d.settle();
            d.key("enter");
            d.settle();
            for f in files {
                let html = std::fs::read_to_string(&f).unwrap();
                app.update(d.cx(), |a, cx| {
                    let v = a.detail.as_mut().unwrap();
                    let mut now = (**v.detail.as_ref().unwrap()).clone();
                    now.body_html = html;
                    let now = Arc::new(now);
                    v.detail = Some(now.clone());
                    a.queue_images(&now, true, cx);
                });
                for _ in 0..1000 {
                    d.settle();
                    let waiting = |s: &ImageState| matches!(s, ImageState::Loading);
                    if !app.read(d.cx()).images.values().any(waiting) {
                        break;
                    }
                    turn();
                }
                d.settle();
                for (k, s) in &app.read(d.cx()).images {
                    if let ImageState::Failed(e) = s {
                        println!("failed: {k}: {e}");
                    }
                }
                if std::env::var_os("SUP_TREE").is_some() {
                    println!("{}", d.tree(None));
                }
                let png = to.join(f.file_stem().unwrap()).with_extension("png");
                println!("{}", d.shot(png.to_str().unwrap()));
                if play {
                    (0..50).for_each(|_| {
                        turn();
                        d.settle();
                    });
                    println!(
                        "{}",
                        d.shot(png.with_extension("later.png").to_str().unwrap())
                    );
                }
            }
            drop(tmp);
        },
    )
}
