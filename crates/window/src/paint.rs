//! Draws everything except the words, which Windows writes on top.

use crate::app::Button;
use crate::canvas::{Canvas, Color, Rect, Shape};
use crate::pace::Pace;
use crate::view::{BASE, Icon, Kind, Tone, View, WIDTH};
use std::time::Duration;

pub struct Theme {
    pub background: Color,
    pub ink: Color,
    pub soft: Color,
    rail: Color,
    panel: Color,
    /// How much ink a button has.
    button: f32,
    /// How strong the curve is.
    strength: f32,
}

pub const LIGHT: Theme = Theme {
    background: Color(0xFF_FFFF),
    ink: Color(0x16_181D),
    soft: Color(0x58_5D69),
    rail: Color(0xE9_EBEF),
    panel: Color(0xF1_F2F5),
    button: 0.08,
    strength: 0.2,
};

pub const DARK: Theme = Theme {
    background: Color(0x1B_1D23),
    ink: Color(0xF6_F7FA),
    soft: Color(0xB4_B9C4),
    rail: Color(0x2C_2F38),
    panel: Color(0x24_272F),
    button: 0.12,
    strength: 0.32,
};

const ORANGE: Color = Color(0xFF_4F2E);
const GRAY: Color = Color(0x8A_909E);

/// The letters of the logo, and its lightning bolt.
const LETTERS: &str = "M0 0H96V26H28V51H79V77H28V124H0Z M110 45H138V124H110Z \
    M157 43H185V83C185 96 192 102 205 102C220 102 231 93 231 79V43H259V124H231V114\
    C223 122 212 126 198 126C172 126 157 111 157 86Z";
const BOLT: &str = "M121 -8H148L131 9H147L111 39L118 19H101Z";

/// What moves by itself.
pub struct Motion {
    copied: f32,
    finished: f32,
    /// From gray to orange.
    life: f32,
    shine: f32,
    /// The person asked Windows for less movement.
    pub calm: bool,
}

impl Motion {
    pub fn new(calm: bool) -> Self {
        Self { copied: 0.0, finished: 0.0, life: 1.0, shine: 0.0, calm }
    }

    pub fn advance(&mut self, view: &View, speed: f64, time: Duration) {
        let time = time.as_secs_f32().min(0.05);
        let ease = |now: f32, goal: f32, rate: f32| {
            if self.calm || (goal - now).abs() < 0.0004 {
                goal
            } else {
                now + (goal - now) * (time * rate).min(1.0)
            }
        };
        // Another copy begins from zero, and does not go backwards to get there.
        let fresh = |now: f32, goal: f32| if goal + 0.2 < now { goal } else { now };
        let (copied, finished) = (view.bar.copied, view.bar.finished);
        self.copied = ease(fresh(self.copied, copied), copied, 10.0);
        self.finished = ease(fresh(self.finished, finished), finished, 10.0).min(self.copied);
        self.life = ease(self.life, f32::from(view.bar.alive), 7.0);
        if view.bar.alive {
            let fast = ((speed.max(1.0).log10() as f32 - 7.0) / 2.4).clamp(0.0, 1.0);
            self.shine = (self.shine + time * (0.22 + 1.1 * fast)) % 1.5;
        }
    }

    /// Whether it is still on its way somewhere.
    pub fn is_moving(&self, view: &View) -> bool {
        self.copied != view.bar.copied
            || self.finished != view.bar.finished
            || self.life != f32::from(view.bar.alive)
    }
}

/// Which button is under the mouse, being pressed, or chosen with the keyboard.
#[derive(Clone, Copy, Default)]
pub struct Touch {
    pub over: Option<Button>,
    pub pressed: Option<Button>,
    pub focus: Option<Button>,
}

pub struct Scene<'a> {
    pub view: &'a View,
    pub theme: &'a Theme,
    pub motion: &'a Motion,
    /// The speed so far, and how many bytes the whole width stands for.
    pub curve: Option<(&'a Pace, u64)>,
    pub touch: Touch,
    pub scale: f32,
}

pub fn paint(canvas: &mut Canvas, scene: &Scene) {
    let &Scene { view, theme, motion, scale, .. } = scene;
    canvas.clear(theme.background);
    curve(canvas, scene);
    if view.height > BASE {
        let below = Rect::new(0.0, BASE, WIDTH, view.height - BASE).scaled(scale);
        canvas.rect(below, theme.panel, 1.0);
    }
    if view.bar.copied > 0.0 || motion.copied > 0.0 || view.bar.state != crate::view::State::Nothing
    {
        let line = |part: f32| Rect::new(0.0, BASE - 3.0, WIDTH * part, 3.0).scaled(scale);
        let color = GRAY.towards(ORANGE, motion.life);
        canvas.rect(line(1.0), theme.rail, 1.0);
        canvas.rect(line(motion.copied), color, 0.4);
        canvas.rect(line(motion.finished), color, 1.0);
    }
    // 14 px high, as wide as its proportion asks.
    let size = 14.0 / 134.0 * scale;
    for (path, color) in [(LETTERS, theme.ink), (BOLT, ORANGE)] {
        let shape = Shape::svg(path).placed(size, 16.0 * scale, 9.0 * scale + 8.0 * size);
        canvas.shape(&shape, color, 1.0);
    }
    buttons(canvas, scene);
    for &(icon, x, y, tone) in &view.icons {
        let color = match tone {
            Tone::Ink => theme.ink,
            Tone::Soft => theme.soft,
            Tone::Reverse => theme.background,
        };
        for (shape, alpha) in drawing(icon, scale) {
            canvas.shape(&shape.placed(1.0, x * scale, y * scale), color, alpha);
        }
    }
}

fn buttons(canvas: &mut Canvas, scene: &Scene) {
    let &Scene { view, theme, scale, touch, .. } = scene;
    for control in &view.controls {
        let is = |which: Option<Button>| which == Some(control.button);
        let more = match (is(touch.pressed), is(touch.over)) {
            (true, true) => 0.12,
            (false, true) => 0.06,
            _ => 0.0,
        };
        let at = control.at.scaled(scale);
        let rounded = Shape::rounded(at, 6.0 * scale);
        match control.kind {
            Kind::Bare => canvas.rect(at, theme.ink, more),
            Kind::Plain => canvas.shape(&rounded, theme.ink, theme.button + more),
            Kind::Main => canvas.shape(&rounded, theme.ink, 1.0 - more),
            Kind::Checkbox(checked) => {
                let r = Rect::new(control.at.x, control.at.y + 8.0, 16.0, 16.0).scaled(scale);
                let outer = Shape::rounded(r, 3.0 * scale);
                canvas.shape(&outer, theme.ink, if checked { 1.0 } else { 0.55 + more });
                if checked {
                    let points = [(4.0, 8.2), (7.0, 11.0), (12.0, 5.0)]
                        .map(|(x, y)| (r.x + x * scale, r.y + y * scale));
                    canvas.shape(&Shape::line(&points, 1.6 * scale), theme.panel, 1.0);
                } else {
                    let inner = Shape::rounded(r.grown(-scale), 2.0 * scale);
                    canvas.shape(&inner, theme.panel, 1.0);
                }
            }
        }
        if is(touch.focus) {
            let r = control.at.grown(if control.kind == Kind::Bare { -2.0 } else { 3.0 });
            let mut points = Shape::outline(r.scaled(scale), 7.0 * scale);
            points.push(points[0]);
            canvas.shape(&Shape::line(&points, 1.5 * scale), theme.ink, 1.0);
        }
    }
}

/// The speed at every moment of the copy, as a silhouette behind the words.
fn curve(canvas: &mut Canvas, scene: &Scene) {
    let &Scene { theme, motion, scale, .. } = scene;
    let Some((pace, total)) = scene.curve.filter(|(pace, _)| pace.has_curve()) else { return };
    let width = canvas.width as f32;
    let (copied, finished) = (motion.copied * width, motion.finished * width);
    if copied < 1.0 {
        return;
    }
    let color = GRAY.towards(ORANGE, motion.life);
    let bottom = BASE * scale;
    let heights: Vec<f32> =
        pace.curve(total, canvas.width).iter().map(|part| bottom - 60.0 * scale * part).collect();
    let center = motion.shine * (copied + 160.0 * scale) - 80.0 * scale;
    let (from, peak, until) = (center - 90.0 * scale, center + 6.0 * scale, center + 30.0 * scale);
    let shines = !motion.calm && scene.view.bar.alive;
    for x in 0..(copied.ceil() as usize).min(canvas.width) {
        let at = x as f32 + 0.5;
        // The part of this column that is already copied, and that is already finished.
        let (is_copied, is_finished) =
            ((copied - x as f32).clamp(0.0, 1.0), (finished - x as f32).clamp(0.0, 1.0));
        let mut alpha = theme.strength * 0.5 * is_copied;
        alpha += (1.0 - alpha) * theme.strength * 0.5 * is_finished;
        if shines && at > from && at < until {
            let glow =
                if at < peak { (at - from) / (peak - from) } else { (until - at) / (until - peak) };
            alpha += (1.0 - alpha) * glow * theme.strength * 0.75 * motion.life * is_copied;
        }
        let top = heights[x];
        let (first, end) = (top.max(0.0) as usize, (bottom as usize).min(canvas.height));
        canvas.blend(x, first, color, alpha * (1.0 - top.fract()));
        let fill = theme.background.towards(color, alpha).0;
        for y in first + 1..end {
            canvas.pixels[y * canvas.width + x] = fill;
        }
        // Its edge joins each column with the next one, however steep it is.
        let next = heights.get(x + 1).copied().unwrap_or(top);
        let (high, low) = (top.min(next) - scale / 2.0, top.max(next) + scale / 2.0);
        for y in high.max(0.0) as usize..(low.ceil() as usize).min(end) {
            let part = (y as f32 + 1.0).min(low) - (y as f32).max(high);
            canvas.blend(x, y, color, 0.55 * part.clamp(0.0, 1.0) * is_copied);
        }
    }
}

/// Icons inside a square of 10 or 14 px.
fn drawing(icon: Icon, scale: f32) -> Vec<(Shape, f32)> {
    let filled = |path: &str| vec![(Shape::svg(path).placed(scale, 0.0, 0.0), 1.0)];
    let line = |points: &[(f32, f32)], width: f32| {
        let points: Vec<_> = points.iter().map(|&(x, y)| (x * scale, y * scale)).collect();
        (Shape::line(&points, width * scale), 1.0)
    };
    match icon {
        Icon::Menu => filled("M0 4H2V6H0Z M4 4H6V6H4Z M8 4H10V6H8Z"),
        Icon::Minimize => vec![line(&[(0.5, 5.5), (9.5, 5.5)], 1.0)],
        Icon::Close => {
            vec![line(&[(1.0, 1.0), (9.0, 9.0)], 1.0), line(&[(9.0, 1.0), (1.0, 9.0)], 1.0)]
        }
        Icon::Pause => filled("M3 2H6V12H3Z M8 2H11V12H8Z"),
        Icon::GoOn => filled("M3.5 1.5L12 7L3.5 12.5Z"),
        Icon::Stop => filled("M3 3H11V11H3Z"),
        Icon::Folder => filled("M1 2.5H5.5L7 4H13V12H1Z"),
        Icon::Arrow => {
            vec![
                line(&[(0.5, 4.0), (12.5, 4.0)], 1.3),
                line(&[(10.0, 1.0), (13.0, 4.0), (10.0, 7.0)], 1.3),
            ]
        }
        Icon::Check => vec![line(&[(1.5, 5.5), (4.7, 8.5), (10.7, 1.9)], 1.6)],
    }
}
