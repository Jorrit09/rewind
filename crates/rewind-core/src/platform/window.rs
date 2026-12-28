/// A window of any app, by the handle the system gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowId(pub isize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    Acrylic,
    Solid,
}

/// The caption area of a window without a system title bar, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameLayout {
    pub caption_height: f32,
    pub button_width: f32,
    pub button_height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameEvent {
    MaximizeHovered(bool),
    MaximizePressed(bool),
    MaximizeClicked,
    Maximized(bool),
    BackdropChanged(Backdrop),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameHit {
    Client,
    Caption,
    MaximizeButton,
    Edge(Edge),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A point inside the client area of a window, with everything in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FramePoint {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub border: f32,
    pub maximized: bool,
    pub full_screen: bool,
}

/// The caption buttons sit in the top right corner: minimize, maximize, close.
pub fn hit_test(layout: &FrameLayout, point: &FramePoint) -> FrameHit {
    if point.full_screen {
        return FrameHit::Client;
    }
    if !point.maximized
        && let Some(edge) = edge(point)
    {
        return FrameHit::Edge(edge);
    }
    let button_width = layout.button_width * point.scale;
    let in_buttons_row = point.y < layout.button_height * point.scale;
    let from_right = point.width - point.x;
    if in_buttons_row && from_right <= 3.0 * button_width {
        if from_right > button_width && from_right <= 2.0 * button_width {
            return FrameHit::MaximizeButton;
        }
        return FrameHit::Client;
    }
    if point.y < layout.caption_height * point.scale {
        return FrameHit::Caption;
    }
    FrameHit::Client
}

fn edge(point: &FramePoint) -> Option<Edge> {
    let left = point.x < point.border;
    let right = point.x >= point.width - point.border;
    let top = point.y < point.border;
    let bottom = point.y >= point.height - point.border;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(Edge::TopLeft),
        (_, true, true, _) => Some(Edge::TopRight),
        (true, _, _, true) => Some(Edge::BottomLeft),
        (_, true, _, true) => Some(Edge::BottomRight),
        (true, ..) => Some(Edge::Left),
        (_, true, ..) => Some(Edge::Right),
        (_, _, true, _) => Some(Edge::Top),
        (.., true) => Some(Edge::Bottom),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: FrameLayout = FrameLayout {
        caption_height: 40.0,
        button_width: 46.0,
        button_height: 32.0,
    };

    fn at(x: f32, y: f32) -> FramePoint {
        FramePoint {
            x,
            y,
            width: 1000.0,
            height: 600.0,
            scale: 1.0,
            border: 8.0,
            maximized: false,
            full_screen: false,
        }
    }

    #[test]
    fn edges_and_corners_resize() {
        assert_eq!(
            hit_test(&LAYOUT, &at(2.0, 300.0)),
            FrameHit::Edge(Edge::Left)
        );
        assert_eq!(
            hit_test(&LAYOUT, &at(995.0, 300.0)),
            FrameHit::Edge(Edge::Right)
        );
        assert_eq!(
            hit_test(&LAYOUT, &at(500.0, 3.0)),
            FrameHit::Edge(Edge::Top)
        );
        assert_eq!(
            hit_test(&LAYOUT, &at(500.0, 597.0)),
            FrameHit::Edge(Edge::Bottom)
        );
        assert_eq!(
            hit_test(&LAYOUT, &at(1.0, 1.0)),
            FrameHit::Edge(Edge::TopLeft)
        );
        assert_eq!(
            hit_test(&LAYOUT, &at(999.0, 1.0)),
            FrameHit::Edge(Edge::TopRight)
        );
        assert_eq!(
            hit_test(&LAYOUT, &at(1.0, 599.0)),
            FrameHit::Edge(Edge::BottomLeft)
        );
        assert_eq!(
            hit_test(&LAYOUT, &at(999.0, 599.0)),
            FrameHit::Edge(Edge::BottomRight)
        );
    }

    #[test]
    fn a_maximized_window_has_no_edges() {
        let point = FramePoint {
            maximized: true,
            ..at(2.0, 20.0)
        };
        assert_eq!(hit_test(&LAYOUT, &point), FrameHit::Caption);
    }

    #[test]
    fn a_full_screen_window_has_no_frame() {
        for (x, y) in [(2.0, 2.0), (400.0, 10.0), (930.0, 16.0)] {
            let point = FramePoint {
                full_screen: true,
                ..at(x, y)
            };
            assert_eq!(hit_test(&LAYOUT, &point), FrameHit::Client);
        }
    }

    #[test]
    fn only_the_middle_button_is_the_maximize_button() {
        assert_eq!(hit_test(&LAYOUT, &at(980.0, 16.0)), FrameHit::Client);
        assert_eq!(
            hit_test(&LAYOUT, &at(930.0, 16.0)),
            FrameHit::MaximizeButton
        );
        assert_eq!(hit_test(&LAYOUT, &at(880.0, 16.0)), FrameHit::Client);
        assert_eq!(hit_test(&LAYOUT, &at(850.0, 16.0)), FrameHit::Caption);
    }

    #[test]
    fn caption_ends_below_the_title_bar() {
        assert_eq!(hit_test(&LAYOUT, &at(930.0, 36.0)), FrameHit::Caption);
        assert_eq!(hit_test(&LAYOUT, &at(400.0, 39.0)), FrameHit::Caption);
        assert_eq!(hit_test(&LAYOUT, &at(400.0, 41.0)), FrameHit::Client);
    }

    #[test]
    fn sizes_follow_the_display_scale() {
        let point = FramePoint {
            scale: 2.0,
            width: 2000.0,
            height: 1200.0,
            ..at(1860.0, 60.0)
        };
        assert_eq!(hit_test(&LAYOUT, &point), FrameHit::MaximizeButton);
        let below = FramePoint { y: 70.0, ..point };
        assert_eq!(hit_test(&LAYOUT, &below), FrameHit::Caption);
    }
}
