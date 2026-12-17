//! Edge switching rules: which machine the pointer moves to when it hits a screen
//! edge, where it lands, and the timing guards. Values come from MECHANICS.md.

/// Number of machine slots in the layout.
pub const SLOTS: usize = 4;
/// Minimum time between two machine switches (ms).
pub const SWITCH_MIN_MS: u128 = 100;
/// Distance from a monitor corner (both axes) inside which switching is blocked (px).
pub const CORNER_BLOCK_PX: i32 = 100;
/// The pointer lands this many pixels inside the opposite edge.
pub const LANDING_INSET_PX: i32 = 2;
/// Universal coordinate range used on the wire.
pub const UNIVERSAL_MAX: i64 = 65535;
/// Relative moves are offset away from zero by this amount so they can't be confused
/// with absolute coordinates.
pub const MOVE_MOUSE_RELATIVE: i32 = 100_000;
/// Positions above this marker are pixel positions rather than universal ones.
pub const XY_BY_PIXEL: i32 = 300_000;
/// Ctrl+Alt+L must be pressed twice within this time to lock every machine (ms).
pub const LOCK_DOUBLE_PRESS_MS: u128 = 500;
/// Three Ctrl taps (four timestamps) within this time switch to "all machines" (ms).
pub const CTRL_TAP_WINDOW_MS: u128 = 400;
/// Modifier release ("release all keys") is throttled to once per this time (ms).
pub const RELEASE_KEYS_THROTTLE_MS: u128 = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// How the four slots are arranged on the desk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Side by side: slot 1 leftmost.
    Horizontal,
    /// Stacked: slot 1 on top. Not in the original app.
    Vertical,
    /// Two by two: [0 1 / 2 3].
    TwoRows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(1)
    }
    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(1)
    }
    pub fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }
}

/// Edge test in the original order: left, right, top, bottom.
/// Left: x < L+1, Right: x >= R-1, Top: y < T+1, Bottom: y >= B-1.
/// A vertical layout tests top and bottom first, so a pointer that slides along the
/// side of the screen into a corner still switches.
pub fn edge_hit(x: i32, y: i32, b: &Rect, layout: Layout) -> Option<Dir> {
    let side = if x < b.left + 1 {
        Some(Dir::Left)
    } else if x >= b.right - 1 {
        Some(Dir::Right)
    } else {
        None
    };
    let end = if y < b.top + 1 {
        Some(Dir::Up)
    } else if y >= b.bottom - 1 {
        Some(Dir::Down)
    } else {
        None
    };
    if layout == Layout::Vertical {
        end.or(side)
    } else {
        side.or(end)
    }
}

/// True when the point is within CORNER_BLOCK_PX of any monitor corner on both axes.
pub fn near_corner(x: i32, y: i32, monitors: &[Rect]) -> bool {
    monitors.iter().any(|m| {
        [
            (m.left, m.top),
            (m.right, m.top),
            (m.left, m.bottom),
            (m.right, m.bottom),
        ]
        .iter()
        .any(|&(cx, cy)| (x - cx).abs() < CORNER_BLOCK_PX && (y - cy).abs() < CORNER_BLOCK_PX)
    })
}

/// Which slot is next in direction `dir`.
/// `valid(i)` says whether slot i holds a known, connected machine.
/// Horizontal: scan for the first valid slot, wrapping only when `circle` is on; up/down do nothing.
/// Vertical: the same scan with down/up in place of right/left; left/right do nothing.
/// Two rows ([0 1 / 2 3]): fixed neighbours, wrapping only when `circle` is on.
pub fn neighbour(
    current: usize,
    dir: Dir,
    layout: Layout,
    circle: bool,
    valid: impl Fn(usize) -> bool,
) -> Option<usize> {
    let forward = match (layout, dir) {
        (Layout::Horizontal, Dir::Right) | (Layout::Vertical, Dir::Down) => Some(true),
        (Layout::Horizontal, Dir::Left) | (Layout::Vertical, Dir::Up) => Some(false),
        _ => None,
    };
    if layout != Layout::TwoRows {
        if forward? {
            let after = (current + 1..SLOTS).find(|&i| valid(i));
            after.or_else(|| (0..current).find(|&i| circle && valid(i)))
        } else {
            let before = (0..current).rev().find(|&i| valid(i));
            before.or_else(|| (current + 1..SLOTS).rev().find(|&i| circle && valid(i)))
        }
    } else {
        let (row, col) = (current / 2, current % 2);
        let target = match dir {
            Dir::Right if col == 0 => Some(current + 1),
            Dir::Right if circle => Some(current - 1),
            Dir::Left if col == 1 => Some(current - 1),
            Dir::Left if circle => Some(current + 1),
            Dir::Up if row == 1 => Some(current - 2),
            Dir::Up if circle => Some(current + 2),
            Dir::Down if row == 0 => Some(current + 2),
            Dir::Down if circle => Some(current - 2),
            _ => None,
        };
        target.filter(|&i| valid(i))
    }
}

/// Where the pointer lands on the new machine: the opposite edge, LANDING_INSET_PX in,
/// keeping the other coordinate.
pub fn landing_point(x: i32, y: i32, dir: Dir, b: &Rect) -> (i32, i32) {
    match dir {
        Dir::Right => (b.left + LANDING_INSET_PX, y),
        Dir::Left => (b.right - LANDING_INSET_PX, y),
        Dir::Up => (x, b.bottom - LANDING_INSET_PX),
        Dir::Down => (x, b.top + LANDING_INSET_PX),
    }
}

/// v' = (v - lo) * 65535 / (hi - lo)
pub fn to_universal(v: i32, lo: i32, hi: i32) -> i32 {
    (((v - lo) as i64 * UNIVERSAL_MAX) / ((hi - lo).max(1) as i64)) as i32
}

/// Inverse of `to_universal`.
pub fn from_universal(u: i32, lo: i32, hi: i32) -> i32 {
    (lo as i64 + (u as i64 * (hi - lo) as i64) / UNIVERSAL_MAX) as i32
}

/// Encode a relative delta for the wire: offset away from zero by MOVE_MOUSE_RELATIVE,
/// zero becomes +MOVE_MOUSE_RELATIVE.
pub fn encode_relative(d: i32) -> i32 {
    if d < 0 {
        d - MOVE_MOUSE_RELATIVE
    } else {
        d + MOVE_MOUSE_RELATIVE
    }
}

pub fn decode_relative(v: i32) -> i32 {
    if v < 0 {
        v + MOVE_MOUSE_RELATIVE
    } else {
        v - MOVE_MOUSE_RELATIVE
    }
}

pub fn is_relative(x: i32, y: i32) -> bool {
    x.abs() >= MOVE_MOUSE_RELATIVE && y.abs() >= MOVE_MOUSE_RELATIVE
}

/// Easy Mouse modes: 0 Disable, 1 Enable, 2 only while Ctrl held, 3 only while Shift held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EasyMouse {
    Disable = 0,
    Enable = 1,
    Ctrl = 2,
    Shift = 3,
}

impl EasyMouse {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::Disable,
            2 => Self::Ctrl,
            3 => Self::Shift,
            _ => Self::Enable,
        }
    }
    pub const ALL: [EasyMouse; 4] = [Self::Disable, Self::Enable, Self::Ctrl, Self::Shift];
    pub fn label(self) -> &'static str {
        match self {
            Self::Disable => "Disable",
            Self::Enable => "Enable",
            Self::Ctrl => "Ctrl",
            Self::Shift => "Shift",
        }
    }
    /// Is switching by moving the pointer to an edge allowed right now?
    pub fn allows(self, ctrl_down: bool, shift_down: bool) -> bool {
        match self {
            Self::Disable => false,
            Self::Enable => true,
            Self::Ctrl => ctrl_down,
            Self::Shift => shift_down,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_row_skips_empty_and_wraps() {
        let valid = |i: usize| i != 1;
        assert_eq!(neighbour(0, Dir::Right, Layout::Horizontal, false, valid), Some(2));
        assert_eq!(neighbour(3, Dir::Right, Layout::Horizontal, false, valid), None);
        assert_eq!(neighbour(3, Dir::Right, Layout::Horizontal, true, valid), Some(0));
        assert_eq!(neighbour(0, Dir::Left, Layout::Horizontal, true, valid), Some(3));
        assert_eq!(neighbour(0, Dir::Up, Layout::Horizontal, true, valid), None);
    }

    #[test]
    fn two_rows() {
        let all = |_| true;
        assert_eq!(neighbour(0, Dir::Right, Layout::TwoRows, false, all), Some(1));
        assert_eq!(neighbour(1, Dir::Right, Layout::TwoRows, false, all), None);
        assert_eq!(neighbour(1, Dir::Right, Layout::TwoRows, true, all), Some(0));
        assert_eq!(neighbour(2, Dir::Up, Layout::TwoRows, false, all), Some(0));
        assert_eq!(neighbour(0, Dir::Up, Layout::TwoRows, true, all), Some(2));
    }

    #[test]
    fn vertical_skips_empty_and_wraps() {
        let valid = |i: usize| i != 1;
        let v = Layout::Vertical;
        assert_eq!(neighbour(0, Dir::Down, v, false, valid), Some(2));
        assert_eq!(neighbour(2, Dir::Up, v, false, valid), Some(0));
        assert_eq!(neighbour(0, Dir::Up, v, false, valid), None);
        assert_eq!(neighbour(3, Dir::Down, v, false, valid), None);
        assert_eq!(neighbour(3, Dir::Down, v, true, valid), Some(0));
        assert_eq!(neighbour(0, Dir::Up, v, true, valid), Some(3));
        assert_eq!(neighbour(0, Dir::Right, v, true, valid), None);
        assert_eq!(neighbour(2, Dir::Left, v, true, valid), None);
    }

    #[test]
    fn corner_goes_the_way_the_layout_runs() {
        let b = Rect { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert_eq!(edge_hit(0, 1079, &b, Layout::Vertical), Some(Dir::Down));
        assert_eq!(edge_hit(1919, 0, &b, Layout::Vertical), Some(Dir::Up));
        assert_eq!(edge_hit(0, 1079, &b, Layout::Horizontal), Some(Dir::Left));
        assert_eq!(edge_hit(0, 1079, &b, Layout::TwoRows), Some(Dir::Left));
        assert_eq!(edge_hit(900, 500, &b, Layout::Vertical), None);
    }

    #[test]
    fn universal_round_trip() {
        let u = to_universal(960, 0, 1920);
        assert!((from_universal(u, 0, 1920) - 960).abs() <= 1);
        assert_eq!(decode_relative(encode_relative(-5)), -5);
        assert_eq!(decode_relative(encode_relative(0)), 0);
    }
}
