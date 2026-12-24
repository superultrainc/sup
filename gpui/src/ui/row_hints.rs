//! Keeps a list's unmeasured rows counted in its scroll range.

use gpui::{Div, ListState, Pixels};
use std::cell::Cell;
use std::rc::Rc;

/// The list forgets every height, guesses included, when its width changes and on its first
/// layout, and a row without one counts as empty: a wheel step would stop at the last
/// measured row. `parent` holds the list as its first child; after each new width it gives
/// the rows without a height `row` again, leaving the scroll position alone. Rows measured
/// that frame are unmeasured again until the next one, at the same height.
pub fn keep_row_hints(parent: Div, list: ListState, width: Rc<Cell<f32>>, row: Pixels) -> Div {
    parent.on_children_prepainted(move |children, _, _| {
        let Some(now) = children.first().map(|b| b.size.width.as_f32()) else {
            return;
        };
        if width.replace(now) != now {
            let _ = list.clone().with_uniform_item_height(row);
        }
    })
}
