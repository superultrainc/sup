//! The small controls the pages share.

use std::sync::OnceLock;

use coffee::*;

use crate::app::{Act, SupApp, theme};
use crate::{BoxShadow, theme::GlassPillStyle};

/// Coffee draws one outer shadow a node; the theme's inset highlights are left out.
pub fn shade(n: Node, shadows: &[BoxShadow]) -> Node {
    let widest = shadows
        .iter()
        .filter(|s| !s.inset)
        .max_by(|a, b| a.blur_radius.total_cmp(&b.blur_radius));
    match widest {
        Some(s) => n.shadow(Shadow {
            x: s.offset.x,
            y: s.offset.y,
            blur: s.blur_radius,
            spread: s.spread_radius,
            color: s.color,
        }),
        None => n,
    }
}

pub fn fill(n: Node, bg: &crate::Background) -> Node {
    match bg {
        crate::Background::Solid(c) => n.bg(*c),
        crate::Background::Gradient(g) => n.bg_gradient(*g),
    }
}

pub fn click(n: Node, act: Act) -> Node {
    n.cursor(Cursor::Pointer)
        .on_click(move |this: &mut SupApp, _, cx| this.run(act.clone(), cx))
}

pub fn logo(h: f32) -> Node {
    static MASK: OnceLock<Pixels> = OnceLock::new();
    let mask = MASK.get_or_init(|| {
        // The file holds coverage as grey, and a tint wants it as alpha.
        let grey =
            image::load_from_memory(include_bytes!("../../gpui/assets/sup-logo-mask-2x.png"));
        let grey = grey.expect("the logo is a valid png").into_luma8();
        Pixels::new(
            grey.width(),
            grey.height(),
            2.0,
            grey.iter().flat_map(|a| [*a; 4]).collect(),
        )
    });
    coffee::image(mask)
        .tint(theme().text_bright)
        .contain()
        .h(h)
        .w(h * 139.0 / 66.0)
}

pub fn github_mark(size: f32, color: Color) -> Node {
    static MARK: OnceLock<Pixels> = OnceLock::new();
    let px = MARK.get_or_init(|| {
        crate::images::decode(include_bytes!("../assets/github.svg"))
            .expect("the mark is a valid svg")
            .pixels
    });
    coffee::image(px).tint(color).contain().w(size).h(size)
}

/// Tests set this: a hidden window never finishes drawing while something turns.
pub static STILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn spinner(size: f32, color: Color) -> Node {
    let n = symbol("arrow.trianglehead.2.clockwise")
        .size(size)
        .color(color);
    if STILL.load(std::sync::atomic::Ordering::Relaxed) {
        n
    } else {
        n.spin(1.1)
    }
}

pub fn keycap(k: &str) -> Node {
    let t = theme();
    let n = row()
        .h(17)
        .min_w(17)
        .px(4.5)
        .rounded(5)
        .items_center()
        .justify_center()
        .bg(t.keycap_fill())
        .border(1.0, t.keycap_border())
        .child(text(k).size(10).color(t.muted));
    shade(n, &t.keycap_shadow())
}

/// A footer hint: what it does, then its key.
pub fn hint(label: &str, key: &str, act: Option<Act>) -> Node {
    let t = theme();
    let n = row()
        .items_center()
        .gap(5)
        .px(6)
        .py(2)
        .rounded(6)
        .child(text(label).size(11.5).color(t.muted))
        .when(!key.is_empty(), |n| n.child(keycap(key)));
    match act {
        Some(a) => click(n, a).hover(move |n| n.bg(t.surface_hover)),
        None => n,
    }
}

pub fn icon_button(key: &str, icon: Node, tip: &str, act: Act) -> Node {
    let t = theme();
    let n = row()
        .key(key)
        .size(32)
        .w(32)
        .h(32)
        .rounded(10)
        .items_center()
        .justify_center()
        .tooltip(tip)
        .label(tip);
    click(n.child(icon), act).hover(move |n| n.bg(t.surface_hover))
}

/// The segmented control: `labels`, which one is on, and what each does.
pub fn segmented(items: &[(&str, bool, Act)], seg_w: f32, seg_h: f32) -> Node {
    let t = theme();
    let mut bar = row()
        .gap(2)
        .p(3)
        .rounded(9.5)
        .bg(t.control_bg())
        .border(1.0, t.border);
    for (label, on, act) in items {
        let on = *on;
        let seg = row()
            .w(seg_w)
            .h(seg_h)
            .rounded(7)
            .items_center()
            .justify_center()
            .when(on, |n| {
                n.bg(t.pill_active_bg()).border(1.0, t.border_strong)
            })
            .child(
                text(label)
                    .size(12.5)
                    .color(if on { t.text_bright } else { t.muted }),
            );
        bar = bar
            .child(click(seg, act.clone()).when(!on, |n| n.hover(move |n| n.bg(t.surface_hover))));
    }
    bar
}

pub fn pill(style: &GlassPillStyle, label: &str, h: f32, act: Act) -> Node {
    let n = row()
        .h(h)
        .px(14)
        .rounded(h / 2.0)
        .items_center()
        .justify_center()
        .border(1.0, style.border);
    let hover = style.hover_fill.clone();
    let n = shade(fill(n, &style.fill), &style.shadow)
        .child(text(label).size(13).weight(600).color(style.fg));
    click(n, act).hover(move |n| fill(n, &hover))
}

pub fn plain_button(label: &str, h: f32, act: Act) -> Node {
    let t = theme();
    let n = row()
        .h(h)
        .px(14)
        .rounded(h / 2.0)
        .items_center()
        .justify_center()
        .bg(t.control_bg())
        .border(1.0, t.border_strong)
        .child(text(label).size(12.5).color(t.text_bright));
    click(n, act).hover(move |n| n.bg(t.surface_hover))
}

/// What the app is doing or just did, in a footer.
pub fn status_line(app: &SupApp) -> Option<Node> {
    let t = theme();
    let status = app.status.as_ref()?;
    let error = status.starts_with("Error");
    let color = if error { t.red_bright } else { t.blue };
    let icon = match (error, status.ends_with('…')) {
        (true, _) => symbol("xmark").size(10).color(color),
        (_, true) => spinner(11.0, color),
        _ => symbol("checkmark").size(10).color(color),
    };
    let line = text(status).size(12).color(color).truncate().max_w(620);
    Some(
        row()
            .items_center()
            .gap(6)
            .shrink(1.0)
            .child(icon)
            .child(line),
    )
}

pub fn footer(left: Node, right: Node) -> Node {
    let t = theme();
    let glass = crate::theme::current_material().is_glass();
    row()
        .w_full()
        .h(32)
        .px(if glass { 16 } else { 24 })
        .bg(t.footer_bg())
        .when(!glass, |n| n.border_t(1.0, t.border))
        .items_center()
        .justify_between()
        .gap(16)
        .child(left)
        .child(right)
}

/// Scrollbars, menus and carets take the theme's look, whatever the Mac is set to.
pub fn match_appearance() {
    use objc2_app_kit::{NSAppearance, NSApplication};
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let name = if theme().is_dark {
        "NSAppearanceNameDarkAqua"
    } else {
        "NSAppearanceNameAqua"
    };
    let look = NSAppearance::appearanceNamed(&objc2_foundation::NSString::from_str(name));
    NSApplication::sharedApplication(mtm).setAppearance(look.as_deref());
}
