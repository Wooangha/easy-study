//! Where the floating menu of a selected item goes (DESIGN §25; web/src/lib/annotations/menu.ts): from the item's
//! box as drawn (a memo card is clamped inside the slide, so its anchor is not where the card is), below it when the
//! visible part of the viewer has room there, else above it, kept inside the viewer sideways; a menu that would cover
//! a memo card is never placed over it. Every extent is in px of one coordinate space (the slide's).

/// A box in px: left / top inclusive, right / bottom exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PxRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PxSize {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuPlaceInput {
    /// The union of the selected items' boxes as drawn.
    pub item: PxRect,
    /// The slide box.
    pub slide: PxRect,
    /// The visible part of the viewer (may extend past the slide).
    pub view: PxRect,
    /// The menu's own size at its widest allowed width (menu_max_width).
    pub menu: PxSize,
    /// Never over the item (a memo card would be covered): the side with more room when neither fits.
    pub outside: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSide {
    Below,
    Above,
    Inside,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuPlace {
    pub side: MenuSide,
    /// The menu's top-left corner, in the same space as the input.
    pub left: f64,
    pub top: f64,
}

/// The gap between an item and its menu.
pub const MENU_GAP_PX: f64 = 8.;

/// Below the item when the menu fits there inside both the slide box and the visible viewer, else above it when it
/// fits there; when neither fits inside the slide (a small zoom, a big item), below or above by the visible viewer
/// alone (the menu hangs over the slide's edge); otherwise inside the item's bottom edge (a rectangle taller than the
/// viewport: the menu sits over its transparent inside), or, `outside`, on the side with more room so a memo card is
/// never covered. Sideways it starts at the item's left edge and stays inside the visible part of the slide.
pub fn place_item_menu(input: &MenuPlaceInput) -> MenuPlace {
    let MenuPlaceInput { item, slide, view, menu, outside } = *input;
    let need = menu.height + MENU_GAP_PX;
    let room_below = view.bottom - item.bottom;
    let room_above = item.top - view.top;
    // Inside the slide box as well: a memo card clamped to the slide's bottom edge gets its menu above it, not in the gap.
    let (within_top, within_bottom) = (slide.top.max(view.top), slide.bottom.min(view.bottom));
    let side = if within_bottom - item.bottom >= need {
        MenuSide::Below
    } else if item.top - within_top >= need {
        MenuSide::Above
    } else if room_below >= need {
        MenuSide::Below
    } else if room_above >= need {
        MenuSide::Above
    } else if outside {
        if room_below >= room_above { MenuSide::Below } else { MenuSide::Above }
    } else {
        MenuSide::Inside
    };
    let top = match side {
        MenuSide::Below => item.bottom + MENU_GAP_PX,
        MenuSide::Above => item.top - MENU_GAP_PX - menu.height,
        MenuSide::Inside => item.bottom - MENU_GAP_PX - menu.height,
    };
    let min_left = slide.left.max(view.left);
    let max_left = slide.right.min(view.right) - menu.width;
    let left = if max_left < min_left { min_left } else { item.left.max(min_left).min(max_left) };
    MenuPlace { side, left, top }
}

/// The width a menu may take: the visible part of the slide (a narrow pane wraps it).
pub fn menu_max_width(slide: &PxRect, view: &PxRect) -> f64 {
    (slide.right.min(view.right) - slide.left.max(view.left)).max(120.)
}

/// The union of several boxes (None for none).
pub fn union_px(boxes: &[PxRect]) -> Option<PxRect> {
    if boxes.is_empty() {
        return None;
    }
    let mut u = PxRect { left: f64::INFINITY, top: f64::INFINITY, right: f64::NEG_INFINITY, bottom: f64::NEG_INFINITY };
    for b in boxes {
        u.left = u.left.min(b.left);
        u.top = u.top.min(b.top);
        u.right = u.right.max(b.right);
        u.bottom = u.bottom.max(b.bottom);
    }
    Some(u)
}

/// Whether two boxes overlap (touching edges do not count).
pub fn overlaps_px(a: &PxRect, b: &PxRect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}
