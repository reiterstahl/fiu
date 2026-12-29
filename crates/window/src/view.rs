//! Where everything goes. Measures are in pixels of a normal screen, and get bigger with the scale
//! of each screen when they are drawn.

use crate::app::{App, Button, Ending, Panel, parts, settled, work};
use crate::canvas::Rect;
use crate::pace::Speed;
use crate::runner::Phase;
use crate::words;

pub const WIDTH: f32 = 560.0;
pub const BASE: f32 = 144.0;
const MARGIN: f32 = 16.0;
const RIGHT: f32 = WIDTH - MARGIN;
/// Problems shown at most. The whole list can be copied.
const LINES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    Normal,
    Strong,
    /// 14 px, for what is read first.
    Title,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ink,
    Soft,
    /// Over a button filled with ink.
    Reverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub words: String,
    pub at: Rect,
    pub font: Font,
    pub tone: Tone,
    pub align: Align,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Menu,
    Minimize,
    Close,
    Pause,
    GoOn,
    Stop,
    Folder,
    Arrow,
    Check,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Of the bar on top: only an icon.
    Bare,
    Plain,
    Main,
    Checkbox(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub button: Button,
    pub at: Rect,
    pub kind: Kind,
    /// For whoever cannot see the icon, and for the tooltip.
    pub name: &'static str,
}

/// What the bar, the curve and the taskbar show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub copied: f32,
    pub finished: f32,
    /// Orange, or gray while nothing moves.
    pub alive: bool,
    pub state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Nothing,
    /// It is not known yet how much there is.
    Counting,
    Going,
    Paused,
    /// It needs the person.
    Asking,
}

pub struct View {
    pub height: f32,
    pub title: String,
    pub texts: Vec<Text>,
    pub icons: Vec<(Icon, f32, f32, Tone)>,
    pub controls: Vec<Control>,
    pub bar: Bar,
}

/// How wide some words are with some font.
pub type Measure<'a> = &'a dyn Fn(&str, Font) -> f32;

struct Builder<'a> {
    view: View,
    measure: Measure<'a>,
}

impl Builder<'_> {
    fn text(&mut self, words: impl Into<String>, at: Rect, font: Font, tone: Tone, align: Align) {
        self.view.texts.push(Text { words: words.into(), at, font, tone, align });
    }

    fn icon_button(&mut self, button: Button, icon: Icon, name: &'static str, x: f32) {
        let at = Rect::new(x, 92.0, 32.0, 32.0);
        self.view.controls.push(Control { button, at, kind: Kind::Plain, name });
        self.view.icons.push((icon, x + 9.0, 101.0, Tone::Ink));
    }

    /// Buttons with words, from left to right or, if `right`, ending at the right margin.
    fn buttons(&mut self, y: f32, right: bool, buttons: &[(Button, &'static str, bool)]) {
        const GAP: f32 = 6.0;
        let font = |main: bool| if main { Font::Strong } else { Font::Normal };
        let widths: Vec<f32> = buttons
            .iter()
            .map(|(_, name, main)| (self.measure)(name, font(*main)).ceil() + 24.0)
            .collect();
        let total = widths.iter().sum::<f32>() + GAP * (buttons.len() - 1) as f32;
        let mut x = if right { RIGHT - total } else { MARGIN };
        for (&(button, name, main), width) in buttons.iter().zip(widths) {
            let at = Rect::new(x, y, width, 32.0);
            let kind = if main { Kind::Main } else { Kind::Plain };
            self.view.controls.push(Control { button, at, kind, name });
            let tone = if main { Tone::Reverse } else { Tone::Ink };
            self.text(name, at, font(main), tone, Align::Center);
            x += width + GAP;
        }
    }

    /// The first two rows: what on the left, and how on the right.
    fn header(&mut self, below: &str, right: &str, right_below: &str, route: Option<(&str, &str)>) {
        let measure = self.measure;
        let side = measure(right, Font::Title).max(measure(right_below, Font::Normal)).ceil() + 1.0;
        let room = RIGHT - MARGIN - if side > 1.0 { side + 24.0 } else { 0.0 };
        if let Some((from, to)) = route {
            // The arrow and the space around it.
            let for_names = room - 30.0;
            let [a, b] = [from, to].map(|name| measure(name, Font::Title).ceil() + 1.0);
            // The long one yields, and if both are long, half each.
            let half = for_names / 2.0;
            let a = a.min(half.max(for_names - b));
            let b = b.min(for_names - a);
            self.text(from, Rect::new(MARGIN, 38.0, a, 20.0), Font::Title, Tone::Ink, Align::Left);
            self.view.icons.push((Icon::Arrow, MARGIN + a + 8.0, 44.5, Tone::Ink));
            let to_at = Rect::new(MARGIN + a + 30.0, 38.0, b, 20.0);
            self.text(to, to_at, Font::Title, Tone::Ink, Align::Left);
        }
        let below_at = Rect::new(MARGIN, 60.0, room, 18.0);
        self.text(below, below_at, Font::Normal, Tone::Soft, Align::Left);
        let right_at = |y, h| Rect::new(RIGHT - side, y, side, h);
        self.text(right, right_at(38.0, 20.0), Font::Title, Tone::Ink, Align::Right);
        self.text(right_below, right_at(60.0, 18.0), Font::Normal, Tone::Soft, Align::Right);
    }

    /// The third row: how many files, how many bytes and how much of everything.
    fn numbers(&mut self, x: f32, files: String, bytes: String, part: Option<f32>, checked: bool) {
        let mut x = x;
        if checked {
            self.view.icons.push((Icon::Check, x, 103.0, Tone::Ink));
            x += 18.0;
        }
        let row = |x: f32, w: f32| Rect::new(x, 99.0, w, 18.0);
        self.text(files, row(x, 220.0), Font::Normal, Tone::Ink, Align::Left);
        let mut right = RIGHT;
        if let Some(part) = part {
            let percent = format!("{} %", (part * 100.0).floor());
            self.text(percent, row(RIGHT - 44.0, 44.0), Font::Strong, Tone::Ink, Align::Right);
            right -= 50.0;
        }
        self.text(bytes, row(right - 190.0, 190.0), Font::Normal, Tone::Soft, Align::Right);
    }

    fn panel(&mut self, title: String, detail: String) {
        let row = |y, h| Rect::new(MARGIN, y, RIGHT - MARGIN, h);
        self.text(title, row(158.0, 20.0), Font::Title, Tone::Ink, Align::Left);
        self.text(detail, row(180.0, 18.0), Font::Normal, Tone::Soft, Align::Left);
        self.view.height = 260.0;
    }
}

pub fn view(app: &App, measure: Measure) -> View {
    let bar = Bar { copied: 0.0, finished: 0.0, alive: true, state: State::Nothing };
    let mut b = Builder {
        view: View {
            height: BASE,
            title: "Fiu".into(),
            texts: Vec::new(),
            icons: Vec::new(),
            controls: Vec::new(),
            bar,
        },
        measure,
    };
    if !app.queue.is_empty() {
        let at = Rect::new(56.0, 7.0, 340.0, 18.0);
        b.text(words::queued(app.queue.len()), at, Font::Normal, Tone::Soft, Align::Left);
    }
    if app.sight.is_some() {
        going(app, &mut b);
    } else if app.done.is_some() {
        done(app, &mut b);
    } else {
        let row = |y, h| Rect::new(MARGIN, y, RIGHT - MARGIN, h);
        b.text(words::drop_here(), row(38.0, 20.0), Font::Title, Tone::Ink, Align::Left);
        b.text(words::or_paste(), row(60.0, 18.0), Font::Normal, Tone::Soft, Align::Left);
        b.buttons(
            92.0,
            false,
            &[
                (Button::ChooseFiles, words::choose_files(), false),
                (Button::ChooseFolder, words::choose_folder(), false),
            ],
        );
    }
    panel(app, &mut b);
    // At the end, so that Tab begins with what matters.
    for (button, icon, name, x) in [
        (Button::Menu, Icon::Menu, words::menu(), 440.0),
        (Button::Minimize, Icon::Minimize, words::minimize(), 480.0),
        (Button::Close, Icon::Close, words::close(), 520.0),
    ] {
        let at = Rect::new(x, 0.0, 40.0, 32.0);
        b.view.controls.push(Control { button, at, kind: Kind::Bare, name });
        b.view.icons.push((icon, x + 15.0, 11.0, Tone::Soft));
    }
    b.view
}

fn going(app: &App, b: &mut Builder) {
    let Some(sight) = &app.sight else { return };
    let numbers = &app.numbers;
    let (copied, finished) = parts(&sight.now, sight.verifies);
    let (done, all) = work(numbers, sight.verifies);
    let whole = numbers.all_found && numbers.found_bytes > 0;
    let there = (settled(numbers) + done).min(numbers.found_bytes);
    let readable = (there as f64 / numbers.found_bytes.max(1) as f64) as f32;
    let route = (sight.route.from.as_str(), sight.route.to.as_str());
    let waiting = sight.phase == Phase::Waiting;

    let name = numbers.current.file_name().unwrap_or_default().to_string_lossy();
    let speed = match app.pace.speed() {
        Speed::Copying(0.0) => String::new(),
        Speed::Copying(speed) => words::speed(speed),
        Speed::Checking(speed) => words::checking(speed),
    };
    let left = if !numbers.all_found {
        words::counting().into()
    } else if done >= all {
        words::finishing().into()
    } else {
        app.pace.seconds_for(all - done).map(words::left).unwrap_or_default()
    };
    let (below, right, right_below) = if sight.stopping {
        (words::what_arrived_stays().into(), words::finishing().into(), String::new())
    } else if waiting {
        (words::plug_it().into(), words::waiting().into(), String::new())
    } else if sight.paused {
        (words::safe_so_far().into(), words::paused().into(), String::new())
    } else if sight.phase == Phase::Starting {
        (words::getting_ready().into(), String::new(), String::new())
    } else {
        (name.into_owned(), speed, left)
    };
    b.header(&below, &right, &right_below, Some(route));

    let mut x = MARGIN;
    if !sight.stopping {
        if !waiting {
            let (button, icon, name) = if sight.paused {
                (Button::GoOn, Icon::GoOn, words::keep_going())
            } else {
                (Button::Pause, Icon::Pause, words::pause())
            };
            b.icon_button(button, icon, name, x);
            x += 38.0;
        }
        b.icon_button(Button::Stop, Icon::Stop, words::stop(), x);
        x += 46.0;
    }
    let files = numbers.published_files + numbers.confirmed_files;
    b.numbers(
        x,
        words::files(files, numbers.found_files),
        words::copied(
            numbers.copied_bytes + numbers.confirmed_bytes,
            // What stays as it was is not going to be copied.
            numbers.found_bytes.saturating_sub(numbers.left_bytes),
        ),
        whole.then_some(readable),
        sight.verifies,
    );

    let state = if sight.question.is_some() || waiting {
        State::Asking
    } else if sight.paused {
        State::Paused
    } else if numbers.all_found {
        State::Going
    } else {
        State::Counting
    };
    let alive = app.is_moving() && !sight.stopping;
    b.view.bar = Bar { copied, finished, alive, state };
    let status = match state {
        State::Paused => words::paused().to_owned(),
        State::Asking if waiting => words::waiting().to_owned(),
        _ if whole => format!("{} %", (readable * 100.0).floor()),
        _ => words::counting().to_owned(),
    };
    b.view.title = format!("{status} · {} → {}", route.0, route.1);
}

fn done(app: &App, b: &mut Builder) {
    let Some(done) = &app.done else { return };
    let (right, below) = match done.ending {
        Ending::Whole => (words::done(), words::each_checked().into()),
        Ending::Unchecked => (words::done_unchecked(), words::not_checked().into()),
        Ending::Skipped(count) => (words::done_unchecked(), words::skipped(count)),
        Ending::Stopped => (words::stopped(), words::what_arrived_stays().into()),
        Ending::WithTrouble => (words::with_problems(), words::what_arrived_stays().into()),
    };
    b.header(&below, right, "", Some((&done.route.from, &done.route.to)));
    b.icon_button(Button::OpenFolder, Icon::Folder, words::open_folder(), MARGIN);
    let last = &done.last;
    let (copied, finished) = parts(last, done.verifies);
    let whole = !matches!(done.ending, Ending::Stopped | Ending::WithTrouble);
    let files = last.published_files + last.confirmed_files;
    b.numbers(
        MARGIN + 46.0,
        words::files(files, last.found_files),
        words::size(last.published_bytes + last.confirmed_bytes),
        None,
        done.verifies && files > 0,
    );
    let (copied, finished) = if whole { (1.0, 1.0) } else { (copied, finished) };
    b.view.bar = Bar { copied, finished, alive: whole, state: State::Nothing };
    b.view.title = format!("{right} · {} → {}", done.route.from, done.route.to);
}

fn panel(app: &App, b: &mut Builder) {
    match app.panel() {
        Panel::Nothing => {}
        Panel::Stop => {
            b.panel(words::stop_question().into(), words::stop_detail().into());
            b.buttons(
                212.0,
                true,
                &[
                    (Button::StopForGood, words::stop_for_good(), false),
                    (Button::ForLater, words::for_later(), false),
                    (Button::KeepCopying, words::keep_copying(), true),
                ],
            );
        }
        Panel::Question(question) => {
            b.panel(
                words::exists(&question.name),
                words::sides(&question.arriving, &question.there),
            );
            let name = words::same_for_all();
            let width = (b.measure)(name, Font::Normal).ceil();
            let at = Rect::new(MARGIN, 212.0, width + 24.0, 32.0);
            let kind = Kind::Checkbox(app.same_for_all);
            b.view.controls.push(Control { button: Button::SameForAll, at, kind, name });
            let at = Rect::new(MARGIN + 24.0, 219.0, width + 2.0, 18.0);
            b.text(name, at, Font::Normal, Tone::Ink, Align::Left);
            b.buttons(
                212.0,
                true,
                &[
                    (Button::Skip, words::skip(), false),
                    (Button::Replace, words::replace(), false),
                    (Button::KeepBoth, words::keep_both(), true),
                ],
            );
        }
        Panel::Troubles => {
            let all: u64 = app.troubles.iter().map(|t| t.lines.len() as u64 + t.more).sum();
            let row = |y: f32, h| Rect::new(MARGIN, y, RIGHT - MARGIN, h);
            let title = words::problems(all);
            b.text(title, row(158.0, 20.0), Font::Title, Tone::Ink, Align::Left);
            let mut y = 182.0;
            let shown = if all as usize > LINES { LINES - 1 } else { LINES };
            for (path, why) in app.troubles.iter().flat_map(|t| &t.lines).take(shown) {
                let name = path.rsplit('\\').find(|part| !part.is_empty()).unwrap_or(path);
                let text = format!("{name}: {why}");
                b.text(text, row(y, 18.0), Font::Normal, Tone::Soft, Align::Left);
                y += 20.0;
            }
            if all as usize > LINES {
                let text = words::and_more(all - shown as u64);
                b.text(text, row(y, 18.0), Font::Normal, Tone::Soft, Align::Left);
                y += 20.0;
            }
            let mut buttons = vec![(Button::CopyList, words::copy_list(), false)];
            if app.can_retry() {
                buttons.push((Button::Retry, words::retry(), false));
            }
            buttons.push((Button::Fine, words::fine(), true));
            b.buttons(y + 12.0, true, &buttons);
            b.view.height = y + 12.0 + 32.0 + 16.0;
        }
        Panel::Offer(route) => {
            b.panel(words::left_halfway().into(), format!("{} → {}", route.from, route.to));
            b.buttons(
                212.0,
                true,
                &[
                    (Button::Forget, words::forget(), false),
                    (Button::PickUp, words::keep_going(), true),
                ],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every button can be pressed, and none is on top of another.
    #[track_caller]
    fn assert_tidy(view: &View) {
        for (i, a) in view.controls.iter().enumerate() {
            assert!(a.at.x >= 0.0 && a.at.x + a.at.w <= WIDTH, "{a:?}");
            assert!(a.at.y + a.at.h <= view.height, "{a:?}");
            for b in &view.controls[i + 1..] {
                let apart = a.at.x + a.at.w <= b.at.x
                    || b.at.x + b.at.w <= a.at.x
                    || a.at.y + a.at.h <= b.at.y
                    || b.at.y + b.at.h <= a.at.y;
                assert!(apart, "{a:?} {b:?}");
            }
        }
        assert!(view.texts.iter().all(|text| text.at.x >= 0.0 && text.at.x + text.at.w <= WIDTH));
    }

    #[test]
    fn everything_fits_in_every_state() {
        let measure = |text: &str, _: Font| text.chars().count() as f32 * 7.2;
        let app = App::new(None, true);
        assert_tidy(&view(&app, &measure));
    }
}
