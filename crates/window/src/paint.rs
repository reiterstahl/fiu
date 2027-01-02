//! Draws everything except the words, which Windows writes on top.

use crate::app::Spot;
use crate::canvas::{Canvas, Color, Rect, Shape};
use crate::looks::{ACCENTS, ink_over, readable};
use crate::pace::Pace;
use crate::view::{
    Band, Bar, FADED, FIELD, Icon, Kind, LINE, Paint, Sign, State, Tone, View, WIDTH,
};
use std::time::Duration;

pub struct Theme {
    pub background: Color,
    pub ink: Color,
    pub soft: Color,
    /// Around the window, so that it is not lost over something of its own color.
    pub edge: Color,
    /// Where a line has not arrived yet.
    pub rail: Color,
    /// Behind the buttons.
    pub panel: Color,
    /// A button with the mouse over it, and while it is pressed.
    pub hover: Color,
    pub pressed: Color,
    pub alert: Color,
    pub alert_back: Color,
    /// What was read back and is the same.
    pub good: Color,
    /// How strong the curve is.
    strength: f32,
}

pub const LIGHT: Theme = Theme {
    background: Color(0xFF_FFFF),
    ink: Color(0x16_181D),
    soft: Color(0x58_5D69),
    edge: Color(0xB9_BFCA),
    rail: Color(0xE1_E4EA),
    panel: Color(0xF1_F2F5),
    hover: Color(0xD9_DDE5),
    pressed: Color(0xC9_CED8),
    alert: Color(0xA3_2A10),
    alert_back: Color(0xFF_F0EC),
    good: Color(0x12_7A38),
    strength: 0.2,
};

pub const DARK: Theme = Theme {
    background: Color(0x1B_1D23),
    ink: Color(0xF6_F7FA),
    soft: Color(0xB4_B9C4),
    edge: Color(0x4A_505E),
    rail: Color(0x34_3843),
    panel: Color(0x26_2932),
    hover: Color(0x43_4957),
    pressed: Color(0x50_5665),
    alert: Color(0xFF_9A84),
    alert_back: Color(0x2B_211F),
    good: Color(0x3F_D07A),
    strength: 0.32,
};

/// Black everywhere, and thin lines instead of other backgrounds.
pub const OLED: Theme = Theme {
    background: Color(0),
    ink: Color(0xF6_F7FA),
    soft: Color(0xA6_ABB7),
    edge: Color(0x4A_4E5A),
    rail: Color(0x24_262D),
    panel: Color(0),
    hover: Color(0x2A_2D36),
    pressed: Color(0x3A_3E4A),
    alert: Color(0xFF_9A84),
    alert_back: Color(0),
    good: Color(0x3F_D07A),
    strength: 0.34,
};

impl Theme {
    pub fn tone(&self, tone: Tone, accent: Color) -> Color {
        match tone {
            Tone::Ink => self.ink,
            Tone::Soft => self.soft,
            Tone::Alert => self.alert,
            Tone::Accent => accent,
            Tone::Good => self.good,
            Tone::Faded => self.background.towards(self.soft, FADED),
            Tone::OnAccent(false) => ink_over(accent),
            Tone::OnAccent(true) => ink_over(self.background.towards(accent, FADED)),
        }
    }
}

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
    /// What came from the cloud, and how much that is seen.
    downloaded: f32,
    downloading: f32,
    /// From gray to the color.
    life: f32,
    /// From that color to the green of what was checked.
    checked: f32,
    /// And from there to the one of what is not as it was.
    wrong: f32,
    /// Where the light that goes over the curve is, how fast it goes and how much it is seen.
    shine: f32,
    speed: f32,
    glow: f32,
    /// The person asked Windows for less movement.
    pub calm: bool,
}

impl Motion {
    pub fn new(calm: bool) -> Self {
        Self {
            copied: 0.0,
            finished: 0.0,
            downloaded: 0.0,
            downloading: 0.0,
            life: 1.0,
            checked: 0.0,
            wrong: 0.0,
            shine: 0.0,
            speed: 0.0,
            glow: 0.0,
            calm,
        }
    }

    pub fn advance(&mut self, bar: &Bar, speed: f64, time: Duration) {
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
        let (copied, finished) = (bar.copied, bar.finished);
        self.copied = ease(fresh(self.copied, copied), copied, 10.0);
        self.finished = ease(fresh(self.finished, finished), finished, 10.0).min(self.copied);
        self.downloading = ease(self.downloading, f32::from(bar.downloaded.is_some()), 7.0);
        if let Some(goal) = bar.downloaded {
            self.downloaded = ease(fresh(self.downloaded, goal), goal, 10.0);
        }
        self.life = ease(self.life, f32::from(bar.alive), 7.0);
        self.checked = ease(self.checked, f32::from(bar.checked), 7.0);
        self.wrong = ease(self.wrong, f32::from(bar.wrong), 7.0);
        self.glow = ease(self.glow, f32::from(bar.is_going()), 7.0);
        // A drive that stops for a moment, as they do at the end, does not make it stumble.
        let fast = ((speed.max(1.0).log10() as f32 - 7.0) / 2.4).clamp(0.0, 1.0);
        self.speed = ease(self.speed, fast, 1.5);
        if self.glow > 0.0 {
            self.shine = (self.shine + time * (0.45 + 0.85 * self.speed)) % 1.5;
        }
    }

    /// Whether it is still on its way somewhere.
    pub fn is_moving(&self, bar: &Bar) -> bool {
        self.copied != bar.copied
            || self.finished != bar.finished
            || self.downloading != f32::from(bar.downloaded.is_some())
            || bar.downloaded.is_some_and(|goal| self.downloaded != goal)
            || self.life != f32::from(bar.alive)
            || self.checked != f32::from(bar.checked)
            || self.wrong != f32::from(bar.wrong)
            || self.glow != f32::from(bar.is_going())
    }
}

/// Which button is under the mouse, being pressed, or chosen with the keyboard.
#[derive(Clone, Copy, Default)]
pub struct Touch {
    pub over: Option<Spot>,
    pub pressed: Option<Spot>,
    pub focus: Option<Spot>,
}

pub struct Scene<'a> {
    pub view: &'a View,
    pub theme: &'a Theme,
    /// The one that the person chose, ready to be seen over the background.
    pub accent: Color,
    /// For each of the places of the view: how it moves, and the speed so far.
    pub motions: Vec<(&'a Motion, Option<&'a Pace>)>,
    pub touch: Touch,
    pub scale: f32,
    /// How round Windows cuts the corners of the window, if there is a line around it.
    pub edge: Option<f32>,
}

pub fn paint(canvas: &mut Canvas, scene: &Scene) {
    let &Scene { view, theme, accent, scale, .. } = scene;
    canvas.clear(theme.background);
    for (band, (motion, pace)) in view.bands.iter().zip(&scene.motions) {
        curve(canvas, scene, band, motion, *pace);
    }
    for fill in &view.fills {
        let at = fill.at.scaled(scale);
        let (color, alpha) = match fill.paint {
            Paint::Panel => (theme.panel, 1.0),
            Paint::AlertBack => (theme.alert_back, 1.0),
            Paint::Rail => (theme.rail, 1.0),
            Paint::Accent(alpha) => (accent, alpha),
            Paint::Good(alpha) => (theme.good, alpha),
            Paint::Gray(alpha) => (GRAY, alpha),
            Paint::Over => (theme.hover, 0.5),
            Paint::Chosen => (accent, 0.22),
            Paint::Caret => (theme.ink, 1.0),
        };
        canvas.rect(at, color, alpha);
        let is_block = matches!(fill.paint, Paint::Panel | Paint::AlertBack) && fill.at.w == WIDTH;
        if is_block && color == theme.background {
            // One black over another: only its edge says where it begins.
            canvas.rect(Rect::new(at.x, at.y, at.w, scale.round()), theme.rail, 1.0);
        }
    }
    for (band, (motion, _)) in view.bands.iter().zip(&scene.motions) {
        if band.bar.copied == 0.0 && motion.copied == 0.0 && band.bar.state == State::Nothing {
            continue;
        }
        let y = band.top + LINE - 3.0;
        let line = |part: f32| Rect::new(0.0, y, WIDTH * part, 3.0).scaled(scale);
        let [copied, finished] = colors(scene, motion);
        canvas.rect(line(1.0), theme.rail, 1.0);
        canvas.rect(line(motion.downloaded), theme.soft, 0.7 * motion.downloading);
        canvas.rect(line(motion.copied), copied, 0.4);
        canvas.rect(line(motion.finished), finished, 1.0);
        cloud_light(canvas, scene, band, motion);
    }
    // 14 px high, as wide as its proportion asks.
    let size = 14.0 / 134.0 * scale;
    for (path, color) in [(LETTERS, theme.ink), (BOLT, accent)] {
        let shape = Shape::svg(path).placed(size, 16.0 * scale, 9.0 * scale + 8.0 * size);
        canvas.shape(&shape, color, 1.0);
    }
    for portrait in &view.portraits {
        if let Some(picture) = portrait.picture.get() {
            let alpha = if portrait.is_faded { FADED } else { 1.0 };
            canvas.picture(picture, portrait.at.scaled(scale), alpha);
        }
    }
    buttons(canvas, scene);
    for sign in &view.signs {
        self::sign(canvas, scene, sign);
    }
    if let Some(corner) = scene.edge {
        // Windows 11 knows how to draw it, but it does not show on every computer.
        let whole = Rect::new(0.0, 0.0, canvas.width as f32, canvas.height as f32);
        canvas.shape(&Shape::ring(whole, scale.floor().max(1.0), corner), theme.edge, 0.6);
    }
}

fn sign(canvas: &mut Canvas, scene: &Scene, sign: &Sign) {
    let &Scene { theme, accent, scale, touch, .. } = scene;
    let is_lit = sign.spot.is_some() && sign.spot == touch.over;
    let color = if is_lit { readable(accent, theme.hover) } else { theme.tone(sign.tone, accent) };
    // They are drawn in a square of 14.
    for (shape, alpha) in drawing(sign.icon, scale * sign.size / 14.0) {
        canvas.shape(&shape.placed(1.0, sign.x * scale, sign.y * scale), color, alpha);
    }
}

/// Square, and without anything around until the mouse is over: this is not a web page.
fn buttons(canvas: &mut Canvas, scene: &Scene) {
    let &Scene { view, theme, scale, touch, .. } = scene;
    for control in &view.controls {
        let is = |which: Option<Spot>| which == Some(control.spot);
        let at = control.at.scaled(scale);
        let lit = match (is(touch.pressed), is(touch.over)) {
            (true, true) => Some(theme.pressed),
            (false, true) => Some(theme.hover),
            _ => None,
        };
        let lights = !matches!(control.kind, Kind::Plain | Kind::Field(_));
        if let Some(color) = lit.filter(|_| lights) {
            canvas.rect(at, color, 1.0);
        }
        match control.kind {
            Kind::Flat | Kind::Plain => {}
            Kind::Field(is_typing) => {
                let color = if is_typing { theme.soft } else { theme.edge };
                // The cross at its end is another button.
                let whole = Rect::new(control.at.x, control.at.y, FIELD, control.at.h);
                frame(canvas, whole.scaled(scale), color, scale);
            }
            Kind::Chosen => {
                let height = 2.0 * scale;
                // Above the edge of the window, which is where most of them end.
                let bottom = at.y + at.h - scale.round();
                let line = Rect::new(at.x, bottom - height, at.w, height);
                canvas.rect(line, scene.accent, 1.0);
            }
            Kind::Checkbox(checked) => {
                let r = Rect::new(control.at.x, control.at.y + 9.0, 14.0, 14.0).scaled(scale);
                frame(canvas, r, theme.soft, scale);
                if checked {
                    canvas.rect(r.grown(-3.0 * scale), scene.accent, 1.0);
                }
            }
            Kind::Swatch(accent, chosen) => {
                let color = ACCENTS.get(accent).copied().unwrap_or(GRAY);
                canvas.rect(at.grown(-7.0 * scale), color, 1.0);
                if chosen {
                    frame(canvas, at.grown(-3.0 * scale), theme.ink, scale * 1.5);
                }
            }
        }
        if is(touch.focus) {
            frame(canvas, at, theme.ink, scale);
        }
    }
}

/// The four sides of a rectangle, inside of it and in whole pixels.
fn frame(canvas: &mut Canvas, r: Rect, color: Color, width: f32) {
    let (x, y) = (r.x.round(), r.y.round());
    let (w, h, width) = ((r.x + r.w).round() - x, (r.y + r.h).round() - y, width.round().max(1.0));
    for side in [
        Rect::new(x, y, w, width),
        Rect::new(x, y + h - width, w, width),
        Rect::new(x, y + width, width, h - 2.0 * width),
        Rect::new(x + w - width, y + width, width, h - 2.0 * width),
    ] {
        canvas.rect(side, color, 1.0);
    }
}

/// Of what is copied, and of what is finished.
fn colors(scene: &Scene, motion: &Motion) -> [Color; 2] {
    let finished = scene.accent.towards(scene.theme.good, motion.checked);
    let finished = finished.towards(scene.theme.alert, motion.wrong);
    [scene.accent, finished].map(|color| GRAY.towards(color, motion.life))
}

/// How bright the light is at a point, when it goes from one side to the other of so many pixels.
fn light(motion: &Motion, width: f32, scale: f32, at: f32) -> f32 {
    let center = motion.shine * (width + 160.0 * scale) - 80.0 * scale;
    let (from, peak, until) = (center - 90.0 * scale, center + 6.0 * scale, center + 30.0 * scale);
    let rises = ((at - from) / (peak - from)).min((until - at) / (until - peak)).max(0.0);
    if motion.calm { 0.0 } else { rises * motion.glow * motion.life }
}

/// While everything comes from the cloud there is no curve, and nothing would move until the next
/// piece arrives. A light goes over the line, and a little of it over what is above.
fn cloud_light(canvas: &mut Canvas, scene: &Scene, band: &Band, motion: &Motion) {
    let &Scene { theme, accent, scale, .. } = scene;
    let bottom = (band.top + LINE) * scale;
    let (top, line) = (bottom - 40.0 * scale, bottom - 3.0 * scale);
    for x in 0..canvas.width {
        let glow = light(motion, canvas.width as f32, scale, x as f32 + 0.5) * motion.downloading;
        if glow <= 0.0 {
            continue;
        }
        for y in top.max(0.0) as usize..(bottom as usize).min(canvas.height) {
            let high = (y as f32 - top) / (line - top);
            let alpha = if high >= 1.0 { 1.0 } else { theme.strength * 0.5 * high * high };
            canvas.blend(x, y, accent, alpha * glow);
        }
    }
}

/// The speed at every moment of the copy, as a silhouette behind the words.
fn curve(canvas: &mut Canvas, scene: &Scene, band: &Band, motion: &Motion, pace: Option<&Pace>) {
    let &Scene { theme, scale, .. } = scene;
    let Some(pace) = pace.filter(|pace| pace.has_curve()) else { return };
    let width = canvas.width as f32;
    let (copied, finished) = (motion.copied * width, motion.finished * width);
    if copied < 1.0 {
        return;
    }
    let [on_its_way, done] = colors(scene, motion);
    let bottom = (band.top + LINE) * scale;
    let heights: Vec<f32> = pace
        .curve(band.weight, canvas.width)
        .iter()
        .map(|part| bottom - 40.0 * scale * part)
        .collect();
    for x in 0..(copied.ceil() as usize).min(canvas.width) {
        let at = x as f32 + 0.5;
        // The part of this column that is already copied, and that is already finished.
        let (is_copied, is_finished) =
            ((copied - x as f32).clamp(0.0, 1.0), (finished - x as f32).clamp(0.0, 1.0));
        let color = on_its_way.towards(done, is_finished);
        let mut alpha = theme.strength * 0.5 * is_copied;
        alpha += (1.0 - alpha) * theme.strength * 0.5 * is_finished;
        let glow = light(motion, copied, scale, at);
        alpha += (1.0 - alpha) * glow * theme.strength * 0.75 * is_copied;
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

/// Icons inside a square of 14. Those of the bar on top only use 10.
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
        Icon::Files => filled("M3 1H8V5H12V13H3Z M9 1L12 4H9Z"),
        Icon::Clock => {
            let circle = Rect::new(1.2, 1.2, 11.6, 11.6).scaled(scale);
            let mut around = Shape::outline(circle, 5.8 * scale);
            around.push(around[0]);
            let hands = line(&[(7.0, 3.8), (7.0, 7.3), (9.6, 8.8)], 1.5);
            vec![(Shape::line(&around, 1.5 * scale), 1.0), hands]
        }
        Icon::Down => vec![line(&[(3.0, 5.0), (7.0, 9.0), (11.0, 5.0)], 1.5)],
        Icon::Right => vec![line(&[(5.0, 3.0), (9.0, 7.0), (5.0, 11.0)], 1.5)],
        Icon::Up => vec![line(&[(3.0, 9.0), (7.0, 5.0), (11.0, 9.0)], 1.5)],
        Icon::Arrow => {
            vec![
                line(&[(0.5, 4.0), (12.5, 4.0)], 1.3),
                line(&[(10.0, 1.0), (13.0, 4.0), (10.0, 7.0)], 1.3),
            ]
        }
        Icon::Check => vec![line(&[(1.5, 5.5), (4.7, 8.5), (10.7, 1.9)], 1.6)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_does_not_stumble_and_everything_rests_at_the_end() {
        let bar =
            Bar { copied: 1.0, finished: 0.5, checked: true, state: State::Going, ..Bar::NOTHING };
        let mut motion = Motion::new(false);
        let frame = Duration::from_millis(16);
        for _ in 0..200 {
            motion.advance(&bar, 1.5e9, frame);
        }
        // The drive stops for a moment.
        let step = |motion: &mut Motion, speed| {
            let before = motion.shine;
            motion.advance(&bar, speed, frame);
            (motion.shine - before).rem_euclid(1.5)
        };
        let usual = step(&mut motion, 1.5e9);
        let mut last = usual;
        for _ in 0..60 {
            let now = step(&mut motion, 0.0);
            assert!(now > last * 0.95 && now > usual * 0.3, "{now} {last} {usual}");
            last = now;
        }
        // It is over: it gets to the end without hurry, and then nothing else moves.
        let bar = Bar { finished: 1.0, state: State::Nothing, ..bar };
        let mut frames = 0;
        while motion.is_moving(&bar) {
            motion.advance(&bar, 0.0, frame);
            frames += 1;
        }
        assert!((30..120).contains(&frames), "{frames}");
        let shine = motion.shine;
        motion.advance(&bar, 0.0, frame);
        assert_eq!((motion.shine, motion.finished, motion.checked), (shine, 1.0, 1.0));
    }

    #[test]
    fn a_download_moves_even_if_nothing_arrives() {
        let bar = Bar { downloaded: Some(0.0), state: State::Going, ..Bar::NOTHING };
        let frame = Duration::from_millis(16);
        for calm in [false, true] {
            let mut motion = Motion::new(calm);
            let mut brightest = Vec::new();
            for _ in 0..400 {
                motion.advance(&bar, 0.0, frame);
                let lit = |x: &usize| light(&motion, 440.0, 1.0, *x as f32) * motion.downloading;
                let best = (0..440).max_by(|a, b| lit(a).total_cmp(&lit(b))).unwrap();
                brightest.push((lit(&best) > 0.5).then_some(best));
            }
            let reached = |from, to| brightest.iter().flatten().any(|x| (from..to).contains(x));
            assert_eq!(reached(0, 60) && reached(200, 260) && reached(380, 440), !calm);
            // What arrives is seen in any case.
            let bar = Bar { downloaded: Some(0.5), ..bar };
            (0..200).for_each(|_| motion.advance(&bar, 0.0, frame));
            assert_eq!((motion.downloaded, motion.copied), (0.5, 0.0));
        }
    }

    #[test]
    fn the_edge_goes_all_around_and_follows_the_corners() {
        let (w, h) = (60, 40);
        for corner in [0.0, 8.0] {
            let mut pixels = vec![0; w * h];
            let mut canvas = Canvas { pixels: &mut pixels, width: w, height: h };
            let whole = Rect::new(0.0, 0.0, w as f32, h as f32);
            canvas.shape(&Shape::ring(whole, 1.0, corner), Color(0xFF_FFFF), 1.0);
            let at = |x: usize, y: usize| pixels[y * w + x];
            for (x, y) in [(30, 0), (30, h - 1), (0, 20), (w - 1, 20)] {
                assert_eq!(at(x, y), 0xFF_FFFF, "{x} {y}");
            }
            for (x, y) in [(30, 1), (30, h - 2), (1, 20), (w - 2, 20), (30, 20)] {
                assert_eq!(at(x, y), 0, "{x} {y}");
            }
            assert_eq!(at(0, 0) == 0xFF_FFFF, corner == 0.0);
        }
    }
}
