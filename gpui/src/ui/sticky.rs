//! Keeps a column in view while its row scrolls past, like CSS `position: sticky`.

use gpui::{
    AlignItems, AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, Style, Window, point, px,
};

/// Space left between the content and the edge it sticks to.
const MARGIN: f32 = 20.0;

pub struct Sticky {
    child: AnyElement,
    width: f32,
}

/// `child` in a column `width` wide that is as tall as the row it is in.
pub fn sticky(child: AnyElement, width: f32) -> Sticky {
    Sticky { child, width }
}

/// How far down to move content that starts at `top`, inside a column `column` tall, to stay
/// between `view_top` and `view_bottom`. Content too tall to fit scrolls until its end shows.
fn shift(top: f32, child: f32, column: f32, view_top: f32, view_bottom: f32) -> f32 {
    let wanted = if child + 2.0 * MARGIN <= view_bottom - view_top {
        view_top + MARGIN - top
    } else {
        view_bottom - MARGIN - child - top
    };
    wanted.clamp(0.0, (column - child).max(0.0))
}

impl Element for Sticky {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let child = self.child.request_layout(window, cx);
        let mut style = Style {
            flex_shrink: 0.0,
            align_items: Some(AlignItems::FlexStart),
            ..Style::default()
        };
        style.size.width = px(self.width).into();
        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = window.content_mask().bounds;
        let dy = shift(
            bounds.top().as_f32(),
            window.layout_bounds(*child).size.height.as_f32(),
            bounds.size.height.as_f32(),
            view.top().as_f32(),
            view.bottom().as_f32(),
        );
        window.with_element_offset(point(px(0.0), px(dy)), |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::shift;

    #[test]
    fn short_content_follows_the_top_and_stops_at_the_end() {
        // A 300 px sidebar beside 2000 px of conversation, seen through 100..900.
        let at = |scroll: f32| shift(120.0 - scroll, 300.0, 2000.0, 100.0, 900.0);
        assert_eq!(at(0.0), 0.0);
        assert_eq!(at(500.0), 500.0);
        assert_eq!(at(1900.0), 1700.0);
    }

    #[test]
    fn tall_content_scrolls_to_its_end_before_it_follows() {
        let at = |scroll: f32| shift(120.0 - scroll, 1000.0, 3000.0, 100.0, 900.0);
        assert_eq!(at(200.0), 0.0);
        assert_eq!(at(240.0), 0.0);
        assert_eq!(at(740.0), 500.0);
    }

    #[test]
    fn a_column_shorter_than_its_content_stays_put() {
        assert_eq!(shift(-500.0, 300.0, 200.0, 100.0, 900.0), 0.0);
    }
}
