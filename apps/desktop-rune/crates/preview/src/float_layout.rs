//! Where a floating page sits over the chat, and what dragging its edges makes of it. Follows
//! `apps/web/src/components/preview/previewMiniPlayerLayout.ts`.

const GAP: f32 = 12.0;
/// The picture's own least size, so a wide page may be wider and a tall one narrower.
const LEAST_HEIGHT: f32 = 150.0;
const LEAST_WIDTH: f32 = 240.0;
const USUAL_SIDE: f32 = 320.0;

/// Left, top, width and height, inside the chat.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Frame {
    fn right(&self) -> f32 {
        self.x + self.width
    }

    fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

/// The page's size, and how tall the bar under its picture is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub width: f32,
    pub height: f32,
    pub bar: f32,
}

impl Source {
    fn width_at(&self, height: f32) -> f32 {
        height * self.width / self.height
    }

    fn least(&self) -> f32 {
        self.width_at(LEAST_HEIGHT)
    }

    fn fit(&self, wanted: f32, least: f32, [most_width, most_height]: [f32; 2]) -> [f32; 2] {
        // The bar only makes the picture narrower while its button still fits.
        let by_height =
            self.width_at(most_height - self.bar).max(self.width_at(most_height).min(LEAST_WIDTH));
        let width = wanted.max(least).min(most_width.max(1.0)).min(by_height.max(1.0));
        let picture = width * self.height / self.width;
        [width.round(), (picture + self.bar).min(most_height.max(picture)).round()]
    }
}

fn keep_inside([x, y]: [f32; 2], [width, height]: [f32; 2], room: [f32; 2]) -> [f32; 2] {
    let most = |room: f32, side: f32| (room - side - GAP).max(GAP);
    [x.max(GAP).min(most(room[0], width)), y.max(GAP).min(most(room[1], height))]
}

/// The place someone dragged to, kept inside the chat.
pub fn moved(start: Frame, [dx, dy]: [f32; 2], room: [f32; 2]) -> [f32; 2] {
    keep_inside([start.x + dx, start.y + dy], [start.width, start.height], room)
}

/// Where to draw it. `above` is what already hangs from the top of the chat, such as the details
/// card, which would cover it.
pub fn place(
    width: Option<f32>,
    position: Option<[f32; 2]>,
    source: Source,
    room: [f32; 2],
    above: &[Frame],
) -> Frame {
    let most = [room[0] - 2.0 * GAP, room[1] - 2.0 * GAP];
    let usual = USUAL_SIDE.min(source.width_at(USUAL_SIDE));
    let least = width.unwrap_or_else(|| source.least());
    let size @ [width, height] = source.fit(width.unwrap_or(usual), least, most);
    let wanted = position.unwrap_or([room[0] - GAP - width, GAP]);
    let [x, y] = keep_inside(wanted, size, room);
    let at = |x: f32, y: f32| Frame { x, y, width, height };
    let covered = |frame: &Frame| {
        above
            .iter()
            .any(|it| frame.x < it.right() && frame.right() > it.x && frame.y < it.bottom() + GAP)
    };
    let first = at(x, y);
    if !covered(&first) {
        return first;
    }
    let below = above.iter().map(|it| at(x, it.bottom() + GAP));
    let beside = above.iter().map(|it| at(it.x - GAP - width, y));
    let distance = |frame: &Frame| (frame.x - x).abs() + (frame.y - y).abs();
    below
        .chain(beside)
        .filter(|frame| keep_inside([frame.x, frame.y], size, room) == [frame.x, frame.y])
        .filter(|frame| !covered(frame))
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .unwrap_or(first)
}

/// Which way an edge or a corner pulls: -1, 0 or 1 across and down.
pub type Edge = [f32; 2];

/// The frame after pulling `edge`. The page keeps its shape and the opposite edges stay.
pub fn resized(
    start: Frame,
    edge: Edge,
    [dx, dy]: [f32; 2],
    source: Source,
    room: [f32; 2],
) -> Frame {
    let [across, down] = edge;
    let most_width = match across {
        -1.0 => start.right() - GAP,
        1.0 => room[0] - GAP - start.x,
        _ => room[0] - 2.0 * GAP,
    };
    let most_height = match down {
        -1.0 => start.bottom() - GAP,
        1.0 => room[1] - GAP - start.y,
        _ => room[1] - 2.0 * GAP,
    };
    let by_width = start.width + across * dx;
    let by_height = start.width + source.width_at(down * dy);
    let wanted = match (across != 0.0, down != 0.0) {
        // Onto the diagonal: following only the larger pull would jump where the two cross.
        (true, true) => {
            let weight = (source.height / source.width).powi(2);
            (by_width + by_height * weight) / (1.0 + weight)
        }
        (true, false) => by_width,
        _ => by_height,
    };
    let least = source.least().min(start.width);
    let size @ [width, height] = source.fit(wanted, least, [most_width, most_height]);
    let x = if across < 0.0 { start.right() - width } else { start.x };
    let y = if down < 0.0 { start.bottom() - height } else { start.y };
    let [x, y] = keep_inside([x, y], size, room);
    Frame { x, y, width, height }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: Source = Source { width: 1280.0, height: 800.0, bar: 0.0 };
    const ROOM: [f32; 2] = [900.0, 600.0];

    #[test]
    fn it_starts_in_the_corner_and_never_leaves_the_chat() {
        let first = place(None, None, WIDE, ROOM, &[]);
        assert_eq!(first, Frame { x: 568.0, y: 12.0, width: 320.0, height: 200.0 });
        assert_eq!(moved(first, [500.0, 900.0], ROOM), [568.0, 388.0]);
        let narrow = place(Some(700.0), Some([200.0, 12.0]), WIDE, [360.0, 600.0], &[]);
        assert_eq!((narrow.x, narrow.width), (12.0, 336.0));
        let phone = Source { width: 390.0, height: 844.0, bar: 34.0 };
        let phone = place(None, None, phone, ROOM, &[]);
        assert_eq!((phone.width, phone.height), (148.0, 354.0));
    }

    #[test]
    fn it_makes_way_for_what_hangs_from_the_top() {
        let card = |height| Frame { x: 608.0, y: 12.0, width: 280.0, height };
        let below = place(None, None, WIDE, ROOM, &[card(100.0)]);
        assert_eq!((below.x, below.y), (568.0, 124.0));
        let beside = place(None, None, WIDE, ROOM, &[card(500.0)]);
        assert_eq!((beside.x, beside.y), (276.0, 12.0));
        let nowhere = place(None, None, WIDE, [420.0, 400.0], &[card(380.0)]);
        assert_eq!((nowhere.x, nowhere.y), (88.0, 12.0));
    }

    #[test]
    fn pulling_an_edge_keeps_the_shape_and_the_other_side() {
        let start = Frame { x: 300.0, y: 200.0, width: 320.0, height: 200.0 };
        let west = resized(start, [-1.0, 0.0], [-80.0, 30.0], WIDE, ROOM);
        assert_eq!(west, Frame { x: 220.0, y: 200.0, width: 400.0, height: 250.0 });
        let south = resized(start, [0.0, 1.0], [0.0, 50.0], WIDE, ROOM);
        assert_eq!(south, Frame { x: 300.0, y: 200.0, width: 400.0, height: 250.0 });
        let corner = resized(start, [1.0, 1.0], [80.0, 50.0], WIDE, ROOM);
        assert_eq!((corner.width, corner.height), (400.0, 250.0));
        let small = resized(start, [1.0, 1.0], [-900.0, -900.0], WIDE, ROOM);
        assert_eq!((small.width, small.height), (240.0, 150.0));
        let large = resized(start, [-1.0, -1.0], [-900.0, -900.0], WIDE, ROOM);
        assert_eq!((large.right(), large.bottom(), large.x), (620.0, 400.0, 12.0));
    }
}
