//! Retained UI in logical canvas units. Build once, then call [Ui::layout]
//! after changes or resizes, [Ui::input] per event, and [Ui::draw] per frame.
//! Nodes paint in creation order. Each panel clips its descendants, including
//! pointer hits. A fixed child is positioned relative to the panel's origin.
//!
//! ```
//! use engine::ui::{Ui, Style, Align};
//! let mut ui = Ui::new();
//! let root = ui.root();
//! ui.set_style(root, Style::row().gap(8).wrap().align(Align::Center));
//! ui.button(root, 1, "계속", Style::default().size(96, 36));
//! ui.button(root, 2, "Options", Style::default().size(96, 36));
//! ui.label(root, "v1", Style::default().fixed(240, 150, 40, 20));
//! ui.layout(320, 180);
//! ui.focus(1);
//! ```
use crate::{
    graphics::{rgb, text_width, DrawList, Rect, WHITE},
    host::{Direction, PointerPhase, UiInput},
};
use alloc::{string::String, vec, vec::Vec};
use taffy::prelude::{self as flex, length, percent, Size, TaffyTree};

/// A handle local to the Ui that created it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Node(usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Start,
    Center,
    End,
    Stretch,
    SpaceBetween,
}
impl Align {
    fn content(self) -> flex::AlignContent {
        use flex::AlignContent as C;
        match self {
            Self::Start => C::START,
            Self::Center => C::CENTER,
            Self::End => C::END,
            Self::Stretch => C::STRETCH,
            Self::SpaceBetween => C::SPACE_BETWEEN,
        }
    }
}

/// Flex box, text and button presentation. Sizes include padding.
#[derive(Clone, Debug)]
#[must_use]
pub struct Style {
    layout: flex::Style,
    font: i32,
    text_align: Option<Align>,
    color: u32,
    background: Option<u32>,
    hover: u32,
    pressed: u32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            layout: flex::Style {
                align_content: flex::AlignContent::START,
                ..Default::default()
            },
            font: 1,
            text_align: None,
            color: WHITE,
            background: None,
            hover: rgb(0x286d87),
            pressed: rgb(0x154857),
        }
    }
}
impl Style {
    pub fn row() -> Self {
        Self::default()
    }
    pub fn column() -> Self {
        let mut s = Self::default();
        s.layout.flex_direction = flex::FlexDirection::Column;
        s
    }
    pub fn wrap(mut self) -> Self {
        self.layout.flex_wrap = flex::FlexWrap::Wrap;
        self
    }
    pub fn gap(mut self, gap: i32) -> Self {
        self.layout.gap = length(gap.max(0));
        self
    }
    pub fn padding(mut self, pad: i32) -> Self {
        self.layout.padding = length(pad.max(0));
        self
    }
    pub fn grow(mut self, amount: f32) -> Self {
        self.layout.flex_grow = amount.max(0.);
        self
    }
    pub fn shrink(mut self, amount: f32) -> Self {
        self.layout.flex_shrink = amount.max(0.);
        self
    }
    pub fn basis(mut self, size: i32) -> Self {
        self.layout.flex_basis = length(size.max(0));
        self
    }
    pub fn width(mut self, width: i32) -> Self {
        self.layout.size.width = length(width.max(0));
        self
    }
    pub fn height(mut self, height: i32) -> Self {
        self.layout.size.height = length(height.max(0));
        self
    }
    pub fn size(self, width: i32, height: i32) -> Self {
        self.width(width).height(height)
    }
    pub fn min_width(mut self, width: i32) -> Self {
        self.layout.min_size.width = length(width.max(0));
        self
    }
    pub fn min_height(mut self, height: i32) -> Self {
        self.layout.min_size.height = length(height.max(0));
        self
    }
    pub fn max_width(mut self, width: i32) -> Self {
        self.layout.max_size.width = length(width.max(0));
        self
    }
    pub fn max_height(mut self, height: i32) -> Self {
        self.layout.max_size.height = length(height.max(0));
        self
    }
    /// Ratio of the parent's available width, e.g. 0.5 for half.
    pub fn width_fraction(mut self, ratio: f32) -> Self {
        self.layout.size.width = percent(ratio.max(0.));
        self
    }
    pub fn height_fraction(mut self, ratio: f32) -> Self {
        self.layout.size.height = percent(ratio.max(0.));
        self
    }
    /// Remove from flex flow and pin to the parent. Use the root for a HUD.
    pub fn fixed(mut self, x: i32, y: i32, width: i32, height: i32) -> Self {
        self.layout.position = flex::Position::Absolute;
        self.layout.inset.left = length(x);
        self.layout.inset.top = length(y);
        self.size(width, height)
    }
    pub fn align(mut self, align: Align) -> Self {
        use flex::AlignItems as A;
        self.layout.align_items = match align {
            Align::Start | Align::SpaceBetween => A::START,
            Align::End => A::END,
            Align::Center => A::CENTER,
            Align::Stretch => A::STRETCH,
        };
        self
    }
    pub fn align_content(mut self, align: Align) -> Self {
        self.layout.align_content = align.content();
        self
    }
    pub fn justify(mut self, align: Align) -> Self {
        self.layout.justify_content = align.content();
        self
    }
    pub fn text_align(mut self, align: Align) -> Self {
        self.text_align = Some(align);
        self
    }
    pub fn font(mut self, size: i32) -> Self {
        self.font = size.clamp(1, 2048);
        self
    }
    pub fn color(mut self, rgba: u32) -> Self {
        self.color = rgba;
        self
    }
    pub fn background(mut self, rgba: u32) -> Self {
        self.background = Some(rgba);
        self
    }
    pub fn hover(mut self, rgba: u32) -> Self {
        self.hover = rgba;
        self
    }
    pub fn pressed(mut self, rgba: u32) -> Self {
        self.pressed = rgba;
        self
    }
}

struct Item {
    key: flex::NodeId,
    parent: Option<Node>,
    style: Style,
    text: String,
    button: Option<u32>,
    enabled: bool,
    bounds: Rect,
    clip: Rect,
    text_origin: (i32, i32),
}
impl Item {
    fn new(
        key: flex::NodeId,
        parent: Option<Node>,
        style: Style,
        text: &str,
        button: Option<u32>,
    ) -> Self {
        Self {
            key,
            parent,
            style,
            text: text.into(),
            button,
            enabled: true,
            bounds: Rect::default(),
            clip: Rect::default(),
            text_origin: (0, 0),
        }
    }
    fn intrinsic(&self) -> Size<f32> {
        let lines = self.text.split('\n').count();
        Size {
            width: text_width(&self.text, self.style.font) as f32,
            height: if self.text.is_empty() {
                0.
            } else {
                lines as f32 * 11. * self.style.font as f32
            },
        }
    }
    fn selectable(&self) -> Option<u32> {
        self.button
            .filter(|_| self.enabled && self.clip.w > 0 && self.clip.h > 0)
    }
}

/// Button IDs are supplied by the caller, unique within the tree, and returned
/// by [Ui::input] upon activation. Node handles are for layout and rendering.
pub struct Ui {
    tree: TaffyTree<Size<f32>>,
    items: Vec<Item>,
    viewport: Rect,
    dirty: bool,
    focus: Option<u32>,
    hover: Option<u32>,
    captures: Vec<(u16, u32)>,
}
impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}
impl Ui {
    pub fn new() -> Self {
        let mut tree = TaffyTree::new();
        let style = Style::column();
        let key = tree.new_leaf(style.layout.clone()).unwrap();
        Self {
            tree,
            items: vec![Item::new(key, None, style, "", None)],
            viewport: Rect::default(),
            dirty: true,
            focus: None,
            hover: None,
            captures: Vec::new(),
        }
    }
    pub fn root(&self) -> Node {
        Node(0)
    }
    fn add(&mut self, parent: Node, text: &str, button: Option<u32>, style: Style) -> Node {
        let key = self.tree.new_leaf(style.layout.clone()).unwrap();
        self.tree.add_child(self.items[parent.0].key, key).unwrap();
        let item = Item::new(key, Some(parent), style, text, button);
        self.tree
            .set_node_context(key, Some(item.intrinsic()))
            .unwrap();
        let node = Node(self.items.len());
        self.items.push(item);
        self.dirty = true;
        node
    }
    pub fn panel(&mut self, parent: Node, style: Style) -> Node {
        self.add(parent, "", None, style)
    }
    pub fn label(&mut self, parent: Node, text: &str, style: Style) -> Node {
        self.add(parent, text, None, style)
    }
    pub fn button(&mut self, parent: Node, id: u32, text: &str, style: Style) -> Node {
        assert!(
            !self.items.iter().any(|n| n.button == Some(id)),
            "button IDs must be unique"
        );
        self.add(parent, text, Some(id), style)
    }
    pub fn set_text(&mut self, node: Node, text: &str) {
        let item = &mut self.items[node.0];
        if item.text == text {
            return;
        }
        item.text.clear();
        item.text.push_str(text);
        self.tree
            .set_node_context(item.key, Some(item.intrinsic()))
            .unwrap();
        self.dirty = true;
    }
    pub fn set_style(&mut self, node: Node, style: Style) {
        let item = &mut self.items[node.0];
        self.tree.set_style(item.key, style.layout.clone()).unwrap();
        item.style = style;
        self.tree
            .set_node_context(item.key, Some(item.intrinsic()))
            .unwrap();
        self.dirty = true;
    }
    pub fn set_enabled(&mut self, node: Node, enabled: bool) {
        let item = &mut self.items[node.0];
        item.enabled = enabled;
        if !enabled {
            if let Some(id) = item.button {
                self.captures.retain(|&(_, b)| b != id);
                self.focus = self.focus.filter(|&f| f != id);
                self.hover = self.hover.filter(|&f| f != id);
            }
        }
    }
    pub fn bounds(&self, node: Node) -> Rect {
        self.items[node.0].bounds
    }
    pub fn visible_bounds(&self, node: Node) -> Rect {
        self.items[node.0].clip
    }

    /// Reflow into logical canvas coordinates. Unchanged trees reuse the
    /// previous layout. The root always fills the viewport.
    pub fn layout(&mut self, width: i32, height: i32) {
        let viewport = Rect::new(0, 0, width.max(0), height.max(0));
        if !self.dirty && viewport == self.viewport {
            return;
        }
        if viewport != self.viewport {
            self.captures.clear();
            self.hover = None;
        }
        self.viewport = viewport;
        self.dirty = false;
        let root = &self.items[0];
        let mut style = root.style.layout.clone();
        style.size = Size {
            width: length(viewport.w),
            height: length(viewport.h),
        };
        if self.tree.style(root.key).unwrap() != &style {
            self.tree.set_style(root.key, style).unwrap();
        }
        self.tree
            .compute_layout_with_measure(
                root.key,
                Size {
                    width: flex::AvailableSpace::Definite(viewport.w as f32),
                    height: flex::AvailableSpace::Definite(viewport.h as f32),
                },
                |input, _, size, style| {
                    let intrinsic = size.copied().unwrap_or(Size::ZERO);
                    taffy::compute_leaf_layout(
                        input,
                        style,
                        |_, _| 0.,
                        |known, _| Size {
                            width: known.width.unwrap_or(intrinsic.width),
                            height: known.height.unwrap_or(intrinsic.height),
                        },
                    )
                },
            )
            .unwrap();
        for index in 0..self.items.len() {
            let (parents, items) = self.items.split_at_mut(index);
            let item = &mut items[0];
            let (origin, clip) = item.parent.map_or((viewport, viewport), |p| {
                (parents[p.0].bounds, parents[p.0].clip)
            });
            let l = self.tree.layout(item.key).unwrap();
            let r = Rect::new(
                origin.x.saturating_add(l.location.x as i32),
                origin.y.saturating_add(l.location.y as i32),
                l.size.width as i32,
                l.size.height as i32,
            );
            item.bounds = r;
            item.clip = r.intersection(clip);
            let text = self
                .tree
                .get_node_context(item.key)
                .copied()
                .unwrap_or(Size::ZERO);
            let pad = l.padding.left as i32;
            let align = item.style.text_align.unwrap_or(if item.button.is_some() {
                Align::Center
            } else {
                Align::Start
            });
            let dx = match align {
                Align::Center => (r.w - text.width as i32) / 2,
                Align::End => r.w.saturating_sub(text.width as i32).saturating_sub(pad),
                _ => pad,
            };
            let dy = (r.h - text.height as i32) / 2 + 2 * item.style.font;
            item.text_origin = (r.x.saturating_add(dx), r.y.saturating_add(dy));
        }
        self.focus = self
            .focus
            .filter(|&f| self.items.iter().any(|i| i.selectable() == Some(f)));
    }
    pub fn draw(&self, d: &mut DrawList<'_, '_>) {
        for item in &self.items {
            let s = &item.style;
            let background = match item.button {
                Some(id) if self.captures.iter().any(|&(_, b)| b == id) => s.pressed,
                Some(id) if self.focus == Some(id) || self.hover == Some(id) => s.hover,
                Some(_) => s.background.unwrap_or(rgb(0x233745)),
                None => s.background.unwrap_or(0),
            };
            d.clipped(item.clip, |d| {
                d.rect(item.bounds, background);
                if !item.text.is_empty() {
                    d.text(
                        item.text_origin.0,
                        item.text_origin.1,
                        s.font,
                        &item.text,
                        s.color,
                    );
                }
            });
        }
    }

    /// Topmost visible button at a logical position. Disabled buttons block
    /// clicks on buttons underneath. Labels are transparent to hit testing.
    pub fn hit_test(&self, x: i32, y: i32) -> Option<u32> {
        self.items
            .iter()
            .rev()
            .find(|item| {
                let r = item.clip;
                item.button.is_some() && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
            })
            .and_then(Item::selectable)
    }
    pub fn focused(&self) -> Option<u32> {
        self.focus
    }

    /// Selectable button under the mouse, if one is hovered.
    pub fn hovered(&self) -> Option<u32> {
        self.hover
    }
    pub fn focus(&mut self, id: u32) -> bool {
        if !self.items.iter().any(|item| item.selectable() == Some(id)) {
            return false;
        }
        self.focus = Some(id);
        true
    }
    fn navigate(&mut self, dir: Direction) {
        self.hover = None;
        let center = |r: Rect| {
            (
                i64::from(r.x) + i64::from(r.w / 2),
                i64::from(r.y) + i64::from(r.h / 2),
            )
        };
        let Some((x, y)) = self
            .items
            .iter()
            .find(|i| i.button.is_some() && i.button == self.focus)
            .map(|i| center(i.clip))
        else {
            self.focus = self.items.iter().find_map(Item::selectable);
            return;
        };
        let best = self
            .items
            .iter()
            .filter_map(|item| {
                let id = item.selectable()?;
                let (u, v) = center(item.clip);
                let (forward, side) = match dir {
                    Direction::Left => (x - u, v - y),
                    Direction::Right => (u - x, v - y),
                    Direction::Up => (y - v, u - x),
                    Direction::Down => (v - y, u - x),
                };
                (forward > 0).then_some((forward + 3 * side.abs(), id))
            })
            .min_by_key(|&(cost, _)| cost);
        if let Some((_, id)) = best {
            self.focus = Some(id)
        }
    }
    /// Pointer down captures its button until up or cancellation. Up only
    /// activates over the same button. Resize is left to the caller because
    /// logical units can differ from the native display's units.
    pub fn input(&mut self, event: UiInput) -> Option<u32> {
        match event {
            UiInput::Resize { .. } | UiInput::Look { .. } => {}
            UiInput::Navigate(dir) => self.navigate(dir),
            UiInput::Activate => return self.focus,
            UiInput::Cancel => {
                self.focus = None;
                self.hover = None;
                self.captures.clear();
            }
            UiInput::Pointer { id, phase, x, y } => {
                let coord = |v: u16, size: i32| ((i64::from(v) * i64::from(size)) >> 16) as i32;
                let hit = self.hit_test(coord(x, self.viewport.w), coord(y, self.viewport.h));
                if id == 0 {
                    self.hover = if phase == PointerPhase::Cancel {
                        None
                    } else {
                        hit
                    };
                }
                if phase == PointerPhase::Move {
                    return None;
                }
                let previous = self
                    .captures
                    .iter()
                    .position(|&(pointer, _)| pointer == id)
                    .map(|i| self.captures.swap_remove(i).1);
                if phase == PointerPhase::Down {
                    self.focus = hit;
                    if let Some(button) = hit {
                        self.captures.push((id, button));
                    }
                } else if phase == PointerPhase::Up && hit == previous {
                    return hit;
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::Canvas;
    fn pointer(id: u16, phase: PointerPhase, x: u16) -> UiInput {
        UiInput::Pointer {
            id,
            phase,
            x,
            y: 16384,
        }
    }
    #[test]
    fn wrapping_and_fixed_elements_share_one_viewport() {
        let mut ui = Ui::new();
        let r = ui.root();
        ui.set_style(r, Style::row().padding(8).gap(4).wrap());
        let a = ui.panel(r, Style::default().size(72, 24).grow(1.));
        let b = ui.panel(r, Style::default().size(72, 24).grow(1.));
        let fixed = ui.panel(r, Style::default().fixed(4, 5, 16, 18));
        ui.layout(200, 120);
        assert_eq!(ui.bounds(a), Rect::new(8, 8, 90, 24));
        assert_eq!(ui.bounds(b), Rect::new(102, 8, 90, 24));
        ui.layout(120, 120);
        assert_eq!(ui.bounds(b), Rect::new(8, 36, 104, 24));
        assert_eq!(ui.bounds(fixed), Rect::new(4, 5, 16, 18));
    }
    #[test]
    fn intrinsic_text_tracks_font_and_changed_caption() {
        let mut ui = Ui::new();
        ui.set_style(ui.root(), Style::row().align(Align::Center));
        let label = ui.label(ui.root(), "I", Style::default().font(2));
        ui.layout(400, 80);
        assert_eq!(ui.bounds(label).w, text_width("I", 2));
        ui.set_text(label, "한글 Aa");
        ui.layout(400, 80);
        assert_eq!(ui.bounds(label).w, text_width("한글 Aa", 2));
        assert_eq!(ui.bounds(label).y, 29);
    }
    #[test]
    fn clipped_button_pixels_and_pointer_hits_agree() {
        let mut ui = Ui::new();
        let frame = ui.panel(ui.root(), Style::default().fixed(2, 3, 6, 6));
        let child = ui.button(
            frame,
            1,
            "",
            Style::default().fixed(-2, 2, 14, 14).background(WHITE),
        );
        ui.layout(12, 12);
        assert_eq!(ui.visible_bounds(child), Rect::new(2, 5, 6, 4));
        let mut canvas = Canvas::scaled(12, 12, 2).unwrap();
        canvas.paint(|list| ui.draw(list));
        for (i, pixel) in canvas.pixels().iter().enumerate() {
            assert_eq!(
                *pixel == WHITE,
                ui.hit_test((i % 24 / 2) as i32, (i / 48) as i32) == Some(1)
            );
        }
    }
    fn two_buttons() -> Ui {
        let mut ui = Ui::new();
        ui.set_style(ui.root(), Style::row());
        for id in [21, 22] {
            ui.button(ui.root(), id, "", Style::default().size(100, 100));
        }
        ui.layout(200, 100);
        ui
    }
    #[test]
    fn mouse_and_multitouch_captures_are_independent() {
        use PointerPhase::*;
        let mut ui = two_buttons();
        ui.input(pointer(0, Down, 0));
        ui.input(pointer(1, Down, 65535));
        ui.input(pointer(2, Down, 0));
        ui.input(pointer(0, Move, 65535));
        assert_eq!(ui.input(pointer(0, Up, 65535)), None);
        assert_eq!(ui.input(pointer(1, Up, 65535)), Some(22));
        assert_eq!(ui.input(pointer(2, Up, 0)), Some(21));
        assert_eq!(ui.input(pointer(1, Up, 65535)), None);
        ui.input(pointer(3, Down, 100));
        ui.input(pointer(3, Cancel, 100));
        assert_eq!(ui.input(pointer(3, Up, 100)), None);
        ui.input(pointer(0, Down, 200));
        ui.layout(150, 100);
        assert_eq!(ui.input(pointer(0, Up, 200)), None);
    }
    #[test]
    fn pad_navigation_follows_geometry_and_skips_disabled_buttons() {
        let mut ui = two_buttons();
        let top = ui.button(ui.root(), 23, "", Style::default().fixed(55, 0, 15, 24));
        ui.layout(200, 100);
        assert!(ui.focus(21));
        ui.input(UiInput::Navigate(Direction::Up));
        assert_eq!(ui.input(UiInput::Activate), Some(23));
        ui.set_enabled(top, false);
        assert_eq!(ui.input(UiInput::Activate), None);
        assert!(!ui.focus(23));
        assert!(ui.focus(21));
        ui.input(UiInput::Navigate(Direction::Right));
        assert_eq!(ui.input(UiInput::Activate), Some(22));
        ui.input(UiInput::Cancel);
        assert_eq!(ui.input(UiInput::Activate), None);
    }
}
