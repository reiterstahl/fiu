//! Where everything goes. Measures are in pixels of a normal screen, and get bigger with the scale
//! of each screen when they are drawn.

use crate::app::{
    App, Asking, Button, Ending, Lane, Offer, Panel, Pending, Report, Retry, Spot, is_last_check,
    is_watched, part_done, parts, settled, work,
};
use crate::canvas::Rect;
use crate::list::{List, Note, ROWS, Row};
use crate::looks::{ACCENTS, Shade, accent_name};
use crate::pace::Speed;
use crate::picture::Later;
use crate::runner::{Audited, Phase};
use crate::words;
use fiu_core::copy::{Active, Doing, Naming, Snapshot};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const WIDTH: f32 = 560.0;
/// The window without anything below.
pub const BASE: f32 = 144.0;
/// How tall every button is, and the bar that holds them.
const BAR: f32 = 32.0;
/// Where the line of the progress ends and the buttons begin.
pub const LINE: f32 = BASE - BAR;
const MARGIN: f32 = 16.0;
const RIGHT: f32 = WIDTH - MARGIN;
/// Around the words of a button. The first one begins so that its icon follows the margin.
const PAD: f32 = 12.0;
/// Failures shown at most. The whole list can be copied.
const FAILURES: usize = 4;
const LATEST: usize = 5;
/// How much is left of what would be gone.
pub const FADED: f32 = 0.4;
const PENDING: usize = 5;
/// Files that are not as in their list, shown at most, and files that the list does not name.
const WRONG: usize = 6;
const EXTRAS: usize = 3;
/// Copies that wait, shown at most.
const QUEUE: usize = 5;
/// How wide the place to search is.
pub const FIELD: f32 = 372.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    Normal,
    Strong,
    /// 14 px, for what is read first.
    Title,
    /// 12 px, for the buttons and the lists.
    Small,
    SmallStrong,
    /// 11 px, for what stands out among others.
    Tag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ink,
    Soft,
    Alert,
    Accent,
    /// About what was read back and is the same.
    Good,
    /// About something that would be gone.
    Faded,
    /// Over the color of the person, which may be faded too.
    OnAccent(bool),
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
    Clock,
    Folder,
    Files,
    Arrow,
    Check,
    Down,
    Up,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sign {
    pub icon: Icon,
    pub x: f32,
    pub y: f32,
    /// The side of the square that holds it.
    pub size: f32,
    pub tone: Tone,
    /// It lights up with this button.
    pub spot: Option<Spot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Nothing around it until the mouse is over.
    Flat,
    /// The same, for the one that is chosen among several.
    Chosen,
    Checkbox(bool),
    /// Its place in the list is what lights up.
    Plain,
    /// Somewhere to type, and whether it is what the keyboard is for.
    Field(bool),
    /// One of the colors.
    Swatch(usize, bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub spot: Spot,
    pub at: Rect,
    pub kind: Kind,
    /// For whoever cannot see the icon, and for the tooltip.
    pub name: &'static str,
}

/// A plain rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    pub at: Rect,
    pub paint: Paint,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Panel,
    AlertBack,
    Rail,
    /// The color of the person, and how much of it.
    Accent(f32),
    /// The green of what was checked, and how much of it.
    Good(f32),
    Gray(f32),
    /// Behind a row of the list: with the mouse over it, or chosen.
    Over,
    Chosen,
    /// Where the words are being typed.
    Caret,
}

/// What the line, the curve and the taskbar show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub copied: f32,
    pub finished: f32,
    /// Up to where it is on this computer, while all that happens is that the cloud brings it.
    pub downloaded: Option<f32>,
    /// In color, or gray while nothing moves.
    pub alive: bool,
    /// What is finished goes in green: everything is there, and it is being checked or already was.
    pub checked: bool,
    /// Something is not as its list says.
    pub wrong: bool,
    pub state: State,
}

impl Bar {
    pub const NOTHING: Self = Self {
        copied: 0.0,
        finished: 0.0,
        downloaded: None,
        alive: true,
        checked: false,
        wrong: false,
        state: State::Nothing,
    };

    /// Whether something is still on its way. At the end it stays still.
    pub fn is_going(&self) -> bool {
        self.alive && self.state != State::Nothing
    }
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

/// The place of one copy in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub copy: u64,
    pub top: f32,
    pub bar: Bar,
    /// How many bytes it has.
    pub weight: u64,
}

/// One of the two files with the same name.
pub struct Portrait {
    pub at: Rect,
    pub picture: Later,
    pub is_faded: bool,
}

pub struct View {
    pub height: f32,
    pub title: String,
    pub fills: Vec<Fill>,
    pub texts: Vec<Text>,
    pub signs: Vec<Sign>,
    pub portraits: Vec<Portrait>,
    pub controls: Vec<Control>,
    /// All of them together, for the taskbar.
    pub bar: Bar,
    /// Where each copy is.
    pub bands: Vec<Band>,
    /// Where the scroll bar of each list goes up and down.
    pub tracks: Vec<(u64, Rect)>,
}

/// How wide some words are with some font.
pub type Measure<'a> = &'a dyn Fn(&str, Font) -> f32;

struct Builder<'a> {
    view: View,
    /// The copy that is being drawn, and where its place begins.
    copy: u64,
    top: f32,
    measure: Measure<'a>,
}

/// A button of a bar: what it does, its icon, its words, and whether it is the usual choice.
type Item = (Button, Option<Icon>, &'static str, bool);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Builder<'_> {
    fn text(&mut self, words: impl Into<String>, at: Rect, font: Font, tone: Tone, align: Align) {
        let at = self.down(at);
        self.view.texts.push(Text { words: words.into(), at, font, tone, align });
    }

    /// Words on a line of 18 px, from one margin to the other or to where it says.
    fn line(&mut self, words: impl Into<String>, y: f32, right: f32, font: Font, tone: Tone) {
        self.text(words, Rect::new(MARGIN, y, right - MARGIN, 18.0), font, tone, Align::Left);
    }

    fn fill(&mut self, at: Rect, paint: Paint) {
        let at = self.down(at);
        self.view.fills.push(Fill { at, paint });
    }

    fn sign(&mut self, icon: Icon, x: f32, y: f32, size: f32, tone: Tone) {
        self.lit(icon, x, y, size, tone, None);
    }

    /// One that lights up with a button.
    fn lit(&mut self, icon: Icon, x: f32, y: f32, size: f32, tone: Tone, button: Option<Button>) {
        let spot = button.map(|button| (self.copy, button));
        self.view.signs.push(Sign { icon, x, y: y + self.top, size, tone, spot });
    }

    fn control(&mut self, button: Button, at: Rect, kind: Kind, name: &'static str) {
        let (spot, at) = ((self.copy, button), self.down(at));
        self.view.controls.push(Control { spot, at, kind, name });
    }

    fn down(&self, at: Rect) -> Rect {
        Rect { y: at.y + self.top, ..at }
    }

    /// There is nothing below that, for now.
    fn end(&mut self, y: f32) {
        self.view.height = self.top + y;
    }

    fn width(&self, words: &str, font: Font) -> f32 {
        (self.measure)(words, font).ceil()
    }

    /// Some buttons in a row, one next to the other. Returns where they begin and end.
    fn buttons(&mut self, y: f32, side: Side, items: &[Item]) -> (f32, f32) {
        let font = |main: bool| if main { Font::SmallStrong } else { Font::Small };
        let widths: Vec<f32> = items
            .iter()
            .map(|&(_, icon, name, main)| {
                let icon = if icon.is_some() { 18.0 } else { 0.0 };
                self.width(name, font(main)) + 1.0 + icon + 2.0 * PAD
            })
            .collect();
        let start = match side {
            Side::Left => MARGIN - PAD,
            Side::Right => RIGHT + PAD - widths.iter().sum::<f32>(),
        };
        let mut x = start;
        for (&(button, icon, name, main), width) in items.iter().zip(widths) {
            let at = Rect::new(x, y, width, BAR);
            self.control(button, at, Kind::Flat, name);
            let mut from = x + PAD;
            if let Some(icon) = icon {
                let tone = Tone::Ink;
                // The cross is drawn for the bar on top, in a smaller square.
                let nudge = if icon == Icon::Close { 2.0 } else { 0.0 };
                let (left, y, button) = (from + nudge, y + 10.0 + nudge, Some(button));
                self.lit(icon, left, y, 12.0, tone, button);
                from += 18.0;
            }
            let words = Rect::new(from, y + 7.0, x + width - PAD - from, 18.0);
            self.text(name, words, font(main), Tone::Ink, Align::Left);
            x += width;
        }
        (start, x)
    }

    /// The first two rows: what on the left, and how on the right.
    fn header(
        &mut self,
        below: &str,
        (right, tone): (&str, Tone),
        right_below: &str,
        route: Option<(&str, &str)>,
    ) {
        let wide = self.width(right, Font::Title).max(self.width(right_below, Font::Normal));
        let side = wide + 1.0;
        let room = RIGHT - MARGIN - if side > 1.0 { side + 24.0 } else { 0.0 };
        if let Some((name, "")) = route {
            self.line_of(name, 34.0, 20.0, room);
        } else if let Some((from, to)) = route {
            // The arrow and the space around it.
            let for_names = room - 30.0;
            let [a, b] = [from, to].map(|name| self.width(name, Font::Title) + 1.0);
            // The long one yields, and if both are long, half each.
            let half = for_names / 2.0;
            let a = a.min(half.max(for_names - b));
            let b = b.min(for_names - a);
            self.text(from, Rect::new(MARGIN, 34.0, a, 20.0), Font::Title, Tone::Ink, Align::Left);
            self.sign(Icon::Arrow, MARGIN + a + 8.0, 40.5, 14.0, Tone::Ink);
            let to_at = Rect::new(MARGIN + a + 30.0, 34.0, b, 20.0);
            self.text(to, to_at, Font::Title, Tone::Ink, Align::Left);
        }
        self.line(below, 55.0, MARGIN + room, Font::Normal, Tone::Soft);
        let right_at = |y, h| Rect::new(RIGHT - side, y, side, h);
        self.text(right, right_at(34.0, 20.0), Font::Title, tone, Align::Right);
        self.text(right_below, right_at(55.0, 18.0), Font::Normal, Tone::Soft, Align::Right);
    }

    /// The title, when nothing goes from one place to another.
    fn line_of(&mut self, name: &str, y: f32, height: f32, room: f32) {
        let at = Rect::new(MARGIN, y, room, height);
        self.text(name, at, Font::Title, Tone::Ink, Align::Left);
    }

    /// The third row: how many files, how many failed, how many bytes and how much of everything.
    /// `check` is the color of the sign, if what arrives is checked.
    fn numbers(
        &mut self,
        files: String,
        failed: u64,
        bytes: String,
        part: Option<f32>,
        check: Option<Tone>,
    ) {
        const Y: f32 = 83.0;
        let mut x = MARGIN;
        if let Some(tone) = check {
            self.sign(Icon::Check, x, Y + 4.0, 12.0, tone);
            x += 18.0;
        }
        let width = self.width(&files, Font::Normal) + 1.0;
        self.text(files, Rect::new(x, Y, width, 18.0), Font::Normal, Tone::Ink, Align::Left);
        x += width + 14.0;
        let mut right = RIGHT;
        if let Some(part) = part {
            let at = Rect::new(RIGHT - 44.0, Y, 44.0, 18.0);
            self.text(percent(part), at, Font::Strong, Tone::Ink, Align::Right);
            right -= 52.0;
        }
        let width = self.width(&bytes, Font::Normal) + 1.0;
        let at = Rect::new(right - width, Y, width, 18.0);
        self.text(bytes, at, Font::Normal, Tone::Soft, Align::Right);
        if failed > 0 {
            let at = Rect::new(x, Y, (right - width - 14.0 - x).max(0.0), 18.0);
            self.text(words::with_trouble(failed), at, Font::Normal, Tone::Alert, Align::Left);
        }
    }

    /// Several in a row, and one of them is chosen.
    fn choices(&mut self, mut x: f32, y: f32, all: &[(Button, &'static str, bool)]) {
        for &(button, name, chosen) in all {
            let font = if chosen { Font::SmallStrong } else { Font::Small };
            let width = self.width(name, Font::SmallStrong) + 1.0 + 2.0 * PAD;
            let kind = if chosen { Kind::Chosen } else { Kind::Flat };
            let at = Rect::new(x, y, width, BAR);
            self.control(button, at, kind, name);
            self.text(name, Rect::new(x, y + 7.0, width, 18.0), font, Tone::Ink, Align::Center);
            x += width;
        }
    }

    /// Three pixels that say how far one thing is.
    fn progress(&mut self, y: f32, copied: f32, finished: f32, alive: bool, checks: bool) {
        let at = |part: f32| Rect::new(MARGIN, y, (RIGHT - MARGIN) * part.clamp(0.0, 1.0), 3.0);
        let paint = |alpha| if alive { Paint::Accent(alpha) } else { Paint::Gray(alpha) };
        self.fill(at(1.0), Paint::Rail);
        self.fill(at(copied), paint(0.4));
        self.fill(at(finished), if alive && checks { Paint::Good(1.0) } else { paint(1.0) });
    }
}

fn percent(part: f32) -> String {
    format!("{} %", (part * 100.0 + 0.0001).floor())
}

fn part(of: u64, whole: u64) -> f32 {
    if whole == 0 { 0.0 } else { (of as f64 / whole as f64).min(1.0) as f32 }
}

/// The name of a file, without where it is.
fn name(path: &str) -> &str {
    path.rsplit('\\').find(|part| !part.is_empty()).unwrap_or(path)
}

fn last_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

pub fn view(app: &App, measure: Measure) -> View {
    let mut b = Builder {
        view: View {
            height: BASE,
            title: "Fiu".into(),
            fills: Vec::new(),
            texts: Vec::new(),
            signs: Vec::new(),
            portraits: Vec::new(),
            controls: Vec::new(),
            bar: Bar::NOTHING,
            bands: Vec::new(),
            tracks: Vec::new(),
        },
        copy: 0,
        top: 0.0,
        measure,
    };
    if let Some(offer) = app.offered.as_ref().filter(|_| app.is_bare() || !app.is_busy()) {
        // Whoever brings something else has already seen how the last one ended.
        offered(offer, &mut b);
    } else if !app.is_bare() {
        let mut title = None;
        for lane in app.lanes.iter().filter(|lane| lane.can_open()) {
            b.begin(lane.id);
            copy(app, lane, &mut b);
            if lane.is_busy() && title.is_none() {
                title = Some(b.view.title.clone());
            }
        }
        // One that is over does not speak for one that is not.
        if let Some(title) = title {
            b.view.title = title;
        }
        b.sum_up(app);
        (b.copy, b.top) = (0, 0.0);
    } else if !app.pending.is_empty() {
        pending(app, &mut b);
    } else {
        empty(app, &mut b);
    }
    if let Some(offer) = app.offered.as_ref().filter(|_| !app.is_bare() && app.is_busy()) {
        (b.copy, b.top) = (0, b.view.height - BAR + 8.0);
        b.fill(Rect::new(0.0, BAR - 8.0, WIDTH, 1.0), Paint::Rail);
        offered(offer, &mut b);
        b.top = 0.0;
    }
    if app.is_dressing {
        looks(app, &mut b);
    }
    if !app.queue.is_empty() {
        queue(app, &mut b);
    }
    (b.copy, b.top) = (0, 0.0);
    top(app, &mut b);
    b.view
}

impl Builder<'_> {
    /// The place of another copy, below the ones that there are.
    fn begin(&mut self, copy: u64) {
        self.copy = copy;
        if !self.view.bands.is_empty() {
            // Only the first one has the bar on top.
            self.top = self.view.height - BAR + 8.0;
            self.fill(Rect::new(0.0, BAR - 8.0, WIDTH, 1.0), Paint::Rail);
        }
        self.end(BASE);
    }

    fn band(&mut self, bar: Bar, weight: u64) {
        self.view.bands.push(Band { copy: self.copy, top: self.top, bar, weight });
    }

    /// What the taskbar shows, and the title.
    fn sum_up(&mut self, app: &App) {
        let going = |band: &&Band| band.bar.state != State::Nothing;
        let going: Vec<Band> = self.view.bands.iter().filter(going).copied().collect();
        let [first, rest @ ..] = &going[..] else {
            self.view.bar = self.view.bands.first().map_or(Bar::NOTHING, |band| band.bar);
            return;
        };
        if rest.is_empty() {
            self.view.bar = first.bar;
            return;
        }
        let has = |state| going.iter().any(|band| band.bar.state == state);
        let state = [State::Asking, State::Counting, State::Going].into_iter().find(|&it| has(it));
        let all = going.iter().map(|band| band.weight as f64).sum::<f64>().max(1.0);
        let far = |part: fn(&Bar) -> f32| {
            going.iter().map(|it| f64::from(part(&it.bar)) * it.weight as f64 / all).sum::<f64>()
        };
        let (copied, finished) = (far(|bar| bar.copied) as f32, far(|bar| bar.finished) as f32);
        let state = state.unwrap_or(State::Paused);
        self.view.bar = Bar { copied, finished, state, ..Bar::NOTHING };
        let far = if state == State::Counting { String::new() } else { percent(copied) + " · " };
        self.view.title = format!("{far}{}", at_once(app));
    }
}

/// How many at once, by what they are.
fn at_once(app: &App) -> String {
    let only_copies = app.lanes.iter().all(|lane| !lane.is_busy() || lane.audit().is_none());
    let count = app.count();
    if only_copies { words::at_once(count) } else { words::things_at_once(count) }
}

/// One copy, with whatever there is to see of it.
fn copy(app: &App, lane: &Lane, b: &mut Builder) {
    if let Some(audit) = lane.audit() {
        return match lane.done.as_ref().and_then(|done| done.report.as_ref()) {
            Some(report) if lane.sight.is_none() => audited(app, lane, report, b),
            _ => auditing(app, lane, audit.checks(), b),
        };
    }
    if lane.sight.is_some() {
        going(app, lane, b);
    } else {
        done(app, lane, b);
    }
    match lane.panel() {
        Panel::Question(_) => question(app, lane, b),
        Panel::Detail if !app.is_dressing => detail(app, lane, b),
        _ => {}
    }
}

/// Nobody has asked for anything yet.
fn empty(app: &App, b: &mut Builder) {
    let title = Rect::new(MARGIN, 34.0, RIGHT - MARGIN, 20.0);
    b.text(words::drop_here(), title, Font::Title, Tone::Ink, Align::Left);
    let below = if app.moves { words::originals_go_last() } else { words::or_paste() };
    b.line(below, 55.0, RIGHT, Font::Normal, Tone::Soft);
    let choices = [
        (Button::ChooseFiles, Some(Icon::Files), words::choose_files(), false),
        (Button::ChooseFolder, Some(Icon::Folder), words::choose_folder(), false),
    ];
    actions(app, &app.lanes[0], b, LINE, &choices);
    let ways = [(false, words::to_copy()), (true, words::to_move())];
    let ways = ways.map(|(moves, name)| (Button::ToMove(moves), None, name, app.moves == moves));
    b.buttons(LINE, Side::Right, &ways);
    // Which one it is does not depend on noticing which letters are thicker.
    for control in &mut b.view.controls {
        if control.spot.1 == Button::ToMove(app.moves) {
            control.kind = Kind::Chosen;
        }
    }
}

/// A list of sums arrived: it may be to check its files, or only one more file to copy.
fn offered(offer: &Offer, b: &mut Builder) {
    let name = last_name(&offer.list);
    let (title, below) = match &offer.peek {
        None => (name, words::looking_at_list().to_owned()),
        Some(Ok(peek)) => (words::is_a_list(&name), words::about_list(peek.files, peek.is_there)),
        Some(Err(why)) => (name, why.clone()),
    };
    b.line_of(&title, 34.0, 20.0, RIGHT - MARGIN);
    b.line(below, 55.0, RIGHT, Font::Normal, Tone::Soft);
    b.fill(Rect::new(0.0, LINE, WIDTH, BAR), Paint::Panel);
    let mut items = Vec::new();
    if !matches!(offer.peek, Some(Err(_))) {
        items.push((Button::CheckOffered, Some(Icon::Check), words::check_files(), true));
    }
    items.push((Button::CopyOffered, Some(Icon::Files), words::copy_offered(), false));
    b.buttons(LINE, Side::Left, &items);
    b.buttons(LINE, Side::Right, &[(Button::LeaveOffered, None, words::cancel(), false)]);
    b.end(BASE);
}

/// The copies that wait for their turn.
fn queue(app: &App, b: &mut Builder) {
    const HIGH: f32 = 34.0;
    (b.copy, b.top) = (0, b.view.height);
    b.fill(Rect::new(0.0, 0.0, WIDTH, 1.0), Paint::Rail);
    b.line(words::in_line(), 6.0, RIGHT, Font::Small, Tone::Soft);
    let mut y = 26.0;
    for waiting in app.queue.iter().take(QUEUE) {
        b.copy = waiting.id;
        let mut right = RIGHT + PAD - 30.0;
        let at = Rect::new(right, y, 30.0, HIGH);
        b.control(Button::LeaveQueue, at, Kind::Flat, words::leave_queue());
        let button = Some(Button::LeaveQueue);
        b.lit(Icon::Close, right + 10.0, y + 12.0, 14.0, Tone::Soft, button);
        right -= 30.0;
        if waiting.audit().is_none() {
            let at = Rect::new(right, y, 30.0, HIGH);
            b.control(Button::Detail, at, Kind::Flat, words::files_button());
            let icon = if waiting.is_open { Icon::Up } else { Icon::Down };
            b.lit(icon, right + 9.0, y + 11.0, 12.0, Tone::Soft, Some(Button::Detail));
        }
        let name = words::start_now();
        let width = b.width(name, Font::Small) + 1.0 + 2.0 * PAD;
        right -= width;
        b.control(Button::StartNow, Rect::new(right, y, width, HIGH), Kind::Flat, name);
        let at = Rect::new(right + PAD, y + 8.0, width - 2.0 * PAD, 18.0);
        b.text(name, at, Font::Small, Tone::Ink, Align::Left);
        right -= 8.0;

        let route = waiting.route.shown();
        let route = match waiting.audit() {
            Some(audit) if audit.checks() => words::check_that(&route),
            Some(_) => words::list_that(&route),
            None if waiting.moves() => format!("{}: {route}", words::to_move()),
            None => route,
        };
        let after = app.waits_for(waiting).map(words::waits_for).unwrap_or_default();
        // The long one yields, but both are always there.
        let told = if after.is_empty() { 0.0 } else { b.width(&after, Font::Small) + 13.0 };
        let room = right - MARGIN;
        let wide = (b.width(&route, Font::Strong) + 1.0).min((room - told).max(room * 0.6));
        let at = Rect::new(MARGIN, y + 8.0, wide, 18.0);
        b.text(route, at, Font::Strong, Tone::Ink, Align::Left);
        let at = Rect::new(MARGIN + wide + 12.0, y + 8.0, (room - wide - 12.0).max(0.0), 18.0);
        b.text(after, at, Font::Small, Tone::Soft, Align::Left);
        y += HIGH;
        if waiting.is_open {
            let shown = Shown { active: &[], moves: waiting.moves(), alive: false };
            y = files(app, &waiting.list, &shown, b, y + 4.0);
        }
    }
    b.copy = 0;
    if app.queue.len() > QUEUE {
        let more = words::and_more((app.queue.len() - QUEUE) as u64);
        b.line(more, y + 2.0, RIGHT, Font::Small, Tone::Soft);
        y += 24.0;
    }
    b.end(y + 6.0);
}

/// The bar on top. At the end, so that Tab begins with what matters.
fn top(app: &App, b: &mut Builder) {
    let mut x = 56.0;
    let mut say = |b: &mut Builder, text: String, font, tone| {
        let width = b.width(&text, font) + 1.0;
        b.text(text, Rect::new(x, 7.0, width, 18.0), font, tone, Align::Left);
        x += width + 14.0;
        (x - width - 14.0, width)
    };
    let at_once = app.count();
    if at_once > 1 {
        say(b, self::at_once(app), Font::Small, Tone::Soft);
    } else if app.lanes.iter().any(Lane::is_moving_away) {
        say(b, words::moving().into(), Font::SmallStrong, Tone::Accent);
    }
    if !app.queue.is_empty() {
        say(b, words::queued(app.queue.len()), Font::Small, Tone::Soft);
    }
    if !app.pending.is_empty() && !app.is_bare() {
        let text = words::pending(app.pending.len());
        let (x, width) = say(b, text, Font::Small, Tone::Soft);
        if at_once == 0 {
            let at = Rect::new(x - PAD, 0.0, width + 2.0 * PAD, BAR);
            b.control(Button::Pending, at, Kind::Flat, words::take_up());
        }
    }
    for (button, icon, name, x) in [
        (Button::Menu, Icon::Menu, words::menu(), 440.0),
        (Button::Minimize, Icon::Minimize, words::minimize(), 480.0),
        (Button::Close, Icon::Close, words::close(), 520.0),
    ] {
        b.control(button, Rect::new(x, 0.0, 40.0, BAR), Kind::Flat, name);
        b.lit(icon, x + 15.0, 11.0, 14.0, Tone::Soft, Some(button));
    }
}

/// The bar with the buttons, or what it asks before doing something that cannot be undone.
fn actions(app: &App, lane: &Lane, b: &mut Builder, y: f32, items: &[Item]) {
    b.fill(Rect::new(0.0, y, WIDTH, BAR), Paint::Panel);
    let can_wait = lane.sight.as_ref().is_some_and(|sight| sight.can_wait);
    let (question, answers): (&str, Vec<Item>) = match app.asking(lane) {
        Asking::Nothing => {
            b.buttons(y, Side::Left, items);
            let has_files = lane.can_open() && lane.audit().is_none();
            if has_files && !app.is_dressing && !matches!(lane.panel(), Panel::Question(_)) {
                let icon = if lane.is_open { Icon::Up } else { Icon::Down };
                b.buttons(
                    y,
                    Side::Right,
                    &[(Button::Detail, Some(icon), words::files_button(), false)],
                );
            }
            return;
        }
        Asking::Stop => {
            let is_copy = lane.audit().is_none();
            let keep = if is_copy { words::keep_copying() } else { words::keep_going() };
            let mut answers = vec![(Button::KeepCopying, None, keep, false)];
            if can_wait {
                answers.push((Button::Postpone, Some(Icon::Clock), words::postpone(), false));
            }
            answers.push((Button::StopForGood, Some(Icon::Stop), words::stop(), true));
            (words::stop_question(), answers)
        }
        Asking::Close => {
            let can_wait = app.can_all_wait();
            let (question, keep) = if app.is_copying() {
                (words::close_question(), words::keep_copying())
            } else {
                (words::reading_question(), words::keep_going())
            };
            let mut answers = vec![
                (Button::KeepCopying, None, keep, false),
                (Button::StopForGood, None, words::stop(), !can_wait),
            ];
            if can_wait {
                let words = words::postpone_and_close();
                answers.push((Button::Postpone, Some(Icon::Clock), words, true));
            }
            (question, answers)
        }
        Asking::Forget => (
            words::forget_question(),
            vec![
                (Button::KeepPending, None, words::no(), false),
                (Button::ForgetForGood, None, words::forget_it(), true),
            ],
        ),
    };
    let (start, _) = b.buttons(y, Side::Right, &answers);
    b.line(question, y + 7.0, start, Font::SmallStrong, Tone::Ink);
}

fn going(app: &App, lane: &Lane, b: &mut Builder) {
    let Some(sight) = &lane.sight else { return };
    let numbers = &lane.numbers;
    let moves = lane.is_moving_away();
    let (copied, finished) = parts(&sight.now, sight.verifies, moves);
    let (done, all) = work(numbers, sight.verifies, moves);
    let whole = numbers.all_found && numbers.found_bytes > 0;
    let there = settled(numbers) + done;
    let readable = part_done(numbers, sight.verifies, moves);
    let route = (sight.route.from.as_str(), sight.route.to.as_str());
    let waiting = sight.phase == Phase::Waiting;

    let name = numbers.current.file_name().unwrap_or_default().to_string_lossy();
    let speed = match lane.pace.speed() {
        Speed::Copying(0.0) => String::new(),
        Speed::Copying(speed) => words::speed(speed),
        Speed::Checking(speed) => words::checking(speed),
    };
    let left = if !numbers.all_found {
        words::counting().into()
    } else if done >= all {
        words::finishing().into()
    } else {
        lane.pace.seconds_for(all - done).map(words::left).unwrap_or_default()
    };
    let all_are = |doing| {
        let mut busy = numbers.active.iter().filter(|it| it.doing != Doing::Waiting).peekable();
        busy.peek().is_some() && busy.all(|it| it.doing == doing)
    };
    let (below, right, right_below) =
        if numbers.listing && !sight.stopping && !waiting && !sight.paused {
            (name.into_owned(), words::making_list().into(), String::new())
        } else if numbers.leaving && !sight.stopping && !waiting && !sight.paused {
            (words::goes_if_same().into(), words::checking_again().into(), left)
        } else if sight.stopping {
            let how = if sight.postponing { words::postponing() } else { words::finishing() };
            (words::what_arrived_stays().into(), how.into(), String::new())
        } else if waiting {
            (words::plug_it().into(), words::waiting().into(), String::new())
        } else if sight.paused {
            (words::safe_so_far().into(), words::paused().into(), String::new())
        } else if sight.phase == Phase::Starting {
            (words::getting_ready().into(), String::new(), String::new())
        } else if numbers.silent {
            let what = words::until_it_is_back().into();
            (name.into_owned(), words::not_answering().into(), what)
        } else if numbers.settling {
            (name.into_owned(), words::settling().into(), String::new())
        } else if all_are(Doing::Downloading) {
            let left = words::left_to_download(numbers.away_bytes);
            (name.into_owned(), words::active_downloading().into(), left)
        } else if all_are(Doing::Recovering) {
            (name.into_owned(), words::active_recovering().into(), String::new())
        } else {
            (name.into_owned(), speed.clone(), left)
        };
    // The bar on top has no room to say it of each one.
    let below = if app.count() > 1 && lane.is_moving_away() {
        format!("{}. {below}", words::moving())
    } else {
        below
    };
    let is_downloading = all_are(Doing::Downloading);
    let (came, coming) = (numbers.downloaded_bytes, numbers.downloaded_bytes + numbers.away_bytes);
    // Until there is something copied, the only thing that goes forward is the download.
    let readable = if is_downloading && there == 0 { part(came, coming.max(1)) } else { readable };
    let checked = is_last_check(&sight.now, sight.verifies);
    let (tone, check) = if checked { (Tone::Good, Tone::Good) } else { (Tone::Ink, Tone::Accent) };
    let tone = if right == speed { tone } else { Tone::Ink };
    b.header(&below, (&right, tone), &right_below, Some(route));
    b.numbers(
        words::files(numbers.published_files + numbers.confirmed_files, numbers.found_files),
        lane.troubles().all,
        if is_downloading {
            words::downloaded(came, coming)
        } else {
            words::copied(
                numbers.copied_bytes + numbers.confirmed_bytes + numbers.kept_bytes,
                // What stays as it was is not going to be copied.
                numbers.found_bytes.saturating_sub(numbers.left_bytes),
            )
        },
        whole.then_some(readable),
        sight.verifies.then_some(check),
    );
    let mut items: Vec<Item> = Vec::new();
    if !sight.stopping {
        if sight.paused {
            items.push((Button::GoOn, Some(Icon::GoOn), words::keep_going(), true));
        } else if !waiting {
            items.push((Button::Pause, Some(Icon::Pause), words::pause(), false));
        }
        if sight.can_wait {
            items.push((Button::Postpone, Some(Icon::Clock), words::postpone(), false));
        }
        items.push((Button::Stop, Some(Icon::Stop), words::stop(), false));
    }
    actions(app, lane, b, LINE, &items);

    let state = if sight.question.is_some() || waiting {
        State::Asking
    } else if sight.paused {
        State::Paused
    } else if numbers.all_found {
        State::Going
    } else {
        State::Counting
    };
    let alive = lane.is_moving() && !sight.stopping;
    let here = numbers.found_bytes.saturating_sub(numbers.away_bytes);
    let downloaded = is_downloading.then(|| part(here, numbers.found_bytes.max(1)).max(copied));
    let bar = Bar { copied, finished, downloaded, alive, checked, wrong: false, state };
    b.band(bar, sight.now.found_bytes);
    let status = match state {
        State::Paused => words::paused().to_owned(),
        State::Asking if waiting => words::waiting().to_owned(),
        _ if whole => percent(readable),
        _ => words::counting().to_owned(),
    };
    b.view.title = format!("{status} · {} → {}", route.0, route.1);
}

fn done(app: &App, lane: &Lane, b: &mut Builder) {
    let Some(done) = &lane.done else { return };
    let last = &done.last;
    let index = app.pending.iter().position(|it| Some(it.old.id) == done.id);
    let reached = index.and_then(|index| app.pending[index].old.reached);
    let (right, below, right_below) = match done.ending {
        Ending::Whole | Ending::Unchecked if done.renamed => {
            (words::moved(), words::same_drive().into(), "")
        }
        Ending::Whole if done.moves => {
            (words::moved_and_checked(), words::checked_before().into(), "")
        }
        Ending::Stopped | Ending::WithTrouble if done.moves && !done.renamed => {
            let below = if last.removed_files == 0 {
                words::originals_stay()
            } else {
                words::some_originals_stay()
            };
            let stopped = done.ending == Ending::Stopped;
            (if stopped { words::stopped() } else { words::with_problems() }, below.into(), "")
        }
        // It would not be true that it is whole. What is missing is said below.
        Ending::Whole if lane.stripped > 0 => (words::done_unchecked(), String::new(), ""),
        Ending::Whole => (words::done(), words::each_checked().into(), ""),
        Ending::Unchecked => (words::done_unchecked(), words::not_checked().into(), ""),
        Ending::Skipped(count) => (words::done_unchecked(), words::skipped(count), ""),
        Ending::Stopped => (words::stopped(), words::what_arrived_stays().into(), ""),
        Ending::Postponed => {
            (words::postponed(), words::unplug_them().into(), words::goes_on_from_there())
        }
        Ending::WithTrouble => (words::with_problems(), words::what_arrived_stays().into(), ""),
    };
    let is_over = !matches!(done.ending, Ending::Stopped | Ending::Postponed);
    let below = match done.ending {
        _ if is_over && lane.stripped > 0 => words::stripped(lane.stripped),
        Ending::Whole | Ending::Unchecked | Ending::Skipped(_) if done.taken_out > 0 => {
            words::stayed_out(done.taken_out)
        }
        Ending::Whole if let Some((list, left_out)) = &done.list => {
            words::left_list(&last_name(list), *left_out)
        }
        _ => below,
    };
    let files = last.published_files + last.confirmed_files;
    let checked = done.verifies && files > 0 && !done.renamed;
    let whole = !matches!(done.ending, Ending::Stopped | Ending::Postponed | Ending::WithTrouble);
    // Green words only if nothing at all is missing.
    let is_all = checked && done.ending == Ending::Whole && lane.stripped == 0;
    let tone = if is_all { Tone::Good } else { Tone::Ink };
    let route = (done.route.from.as_str(), done.route.to.as_str());
    b.header(&below, (right, tone), right_below, Some(route));
    let troubles = lane.troubles();
    let (mut copied, mut finished) = parts(last, done.verifies, false);
    if whole {
        (copied, finished) = (1.0, 1.0);
    }
    let (mut bytes, mut readable) = (words::size(last.safe_bytes()), None);
    if let Some(reached) = reached.filter(|it| it.total > 0 && done.ending == Ending::Postponed) {
        bytes = words::copied(reached.done, reached.total);
        copied = part(reached.done, reached.total);
        finished = copied;
        readable = Some(copied);
    }
    let check = if whole { Tone::Good } else { Tone::Accent };
    let (mut files, mut bytes) = (words::files(files, last.found_files), bytes);
    if done.renamed {
        // Nobody looked inside of the folders.
        (files, bytes) = (words::some_items(last.published_files), String::new());
    }
    b.numbers(files, troubles.all, bytes, readable, checked.then_some(check));
    let open = (Button::OpenFolder, Some(Icon::Folder), words::open_folder(), false);
    let mut items = vec![open];
    if done.list.is_some() {
        items.push((Button::Check, Some(Icon::Check), words::check_now(), false));
    }
    if let (Some(index), Ending::Postponed) = (index, done.ending) {
        items = vec![
            (Button::PickUp(index), Some(Icon::GoOn), words::take_up(), true),
            (Button::Forget(index), Some(Icon::Close), words::forget(), false),
        ];
    }
    actions(app, lane, b, LINE, &items);
    let checked = checked && whole;
    let bar = Bar { copied, finished, alive: whole, checked, ..Bar::NOTHING };
    b.band(bar, last.found_bytes);
    b.view.title = format!("{right} · {} → {}", done.route.from, done.route.to);
}

/// Reading the files of a folder, to check them or to make their list.
fn auditing(app: &App, lane: &Lane, checks: bool, b: &mut Builder) {
    let Some(sight) = &lane.sight else { return };
    let numbers = &lane.numbers;
    let far = |now: &Snapshot| part(now.compared_bytes, now.found_bytes);
    let whole = numbers.all_found && numbers.found_bytes > 0;
    let name = last_name(&numbers.current);
    let (Speed::Copying(speed) | Speed::Checking(speed)) = lane.pace.speed();
    let speed = if speed > 0.0 { words::speed(speed) } else { String::new() };
    let to_read = numbers.found_bytes.saturating_sub(numbers.compared_bytes);
    let left = if !numbers.all_found {
        words::counting().into()
    } else if to_read == 0 {
        words::finishing().into()
    } else {
        lane.pace.seconds_for(to_read).map(words::left).unwrap_or_default()
    };
    let is_away = numbers.active.iter().any(|file| file.doing == Doing::Downloading);
    let (below, right, right_below) = if sight.stopping {
        (words::stopping_it().into(), words::finishing().into(), String::new())
    } else if sight.paused {
        (name, words::paused().into(), String::new())
    } else if numbers.silent {
        (name, words::not_answering().into(), words::until_it_is_back().into())
    } else if is_away && speed.is_empty() {
        (name, words::active_downloading().into(), left)
    } else {
        (name, speed, left)
    };
    let from = &sight.route.from;
    let title = if checks { words::checking_that(from) } else { words::listing_that(from) };
    b.header(&below, (&right, Tone::Ink), &right_below, Some((&title, "")));
    b.numbers(
        words::files(numbers.published_files, numbers.found_files),
        0,
        words::read(numbers.compared_bytes, numbers.found_bytes),
        whole.then(|| far(numbers)),
        None,
    );
    let mut items: Vec<Item> = Vec::new();
    if !sight.stopping {
        items.push(if sight.paused {
            (Button::GoOn, Some(Icon::GoOn), words::keep_going(), true)
        } else {
            (Button::Pause, Some(Icon::Pause), words::pause(), false)
        });
        items.push((Button::Stop, Some(Icon::Stop), words::stop(), false));
    }
    actions(app, lane, b, LINE, &items);
    let state = match (sight.paused, numbers.all_found) {
        (true, _) => State::Paused,
        (_, true) => State::Going,
        _ => State::Counting,
    };
    let far_now = far(&sight.now);
    let alive = lane.is_moving() && !sight.stopping;
    let bar =
        Bar { copied: far_now, finished: far_now, alive, checked: checks, state, ..Bar::NOTHING };
    b.band(bar, sight.now.found_bytes);
    let status = match state {
        State::Paused => words::paused().to_owned(),
        _ if whole => percent(far(numbers)),
        _ => words::counting().to_owned(),
    };
    b.view.title = format!("{status} · {title}");
}

/// What the files were like, one by one if something is not as it was.
fn audited(app: &App, lane: &Lane, report: &Report, b: &mut Builder) {
    let Some(done) = &lane.done else { return };
    let checks = report.audit.checks();
    let nothing = Audited::default();
    let found = report.found.as_ref().unwrap_or(&nothing);
    let (good, wrong, files) = (found.findings.good, found.wrong(), found.files());
    let made = || match &found.list {
        Some(list) => words::made_list(&last_name(list)),
        None => words::no_list().to_owned(),
    };
    let untouched = || if checks { words::stopping_it().to_owned() } else { made() };
    let (right, tone, below) = match (&report.found, done.ending) {
        (Err(why), _) => {
            let title = if checks { words::could_not_check() } else { words::could_not_list() };
            (title.to_owned(), Tone::Alert, why.clone())
        }
        (_, Ending::Stopped) if checks => (words::check_stopped().into(), Tone::Ink, untouched()),
        (_, Ending::Stopped) => (words::stopped_list().into(), Tone::Ink, untouched()),
        _ if found.findings.lost => {
            (words::not_finished().into(), Tone::Alert, words::drive_left().into())
        }
        (_, Ending::Whole) if checks => {
            let words = words::all_the_same(good, found.extras);
            (words::same_as_before().into(), Tone::Good, words)
        }
        (_, Ending::Whole) => (words::done_unchecked().into(), Tone::Ink, made()),
        _ if !checks => (words::not_in_list(wrong), Tone::Alert, made()),
        _ if wrong == found.strange => {
            (words::strange_lines(wrong), Tone::Alert, words::strange_line().into())
        }
        _ => (words::not_as_listed(wrong), Tone::Alert, untouched()),
    };
    b.header(&below, (&right, tone), "", Some((&done.route.from, "")));
    let is_over = report.found.is_ok() && done.ending != Ending::Stopped && !found.findings.lost;
    let is_whole = done.ending == Ending::Whole;
    if report.found.is_ok() {
        let (count, bytes) = if is_over {
            (files, found.findings.bytes)
        } else {
            (done.last.found_files, done.last.compared_bytes)
        };
        let count = if checks && is_over && !is_whole {
            words::still_the_same(good, count)
        } else {
            words::files(good, count)
        };
        b.numbers(count, 0, words::all_read(bytes), None, None);
    }

    let mut y = LINE;
    if !is_whole {
        y = differences(found, b, y);
    }
    let mut items: Vec<Item> = Vec::new();
    if !is_whole && !found.findings.problems.is_empty() {
        items.push((Button::CopyList, Some(Icon::Files), words::copy_names(), false));
    }
    if checks {
        items.push((Button::Check, Some(Icon::Check), words::check_again(), false));
    }
    let open = (Button::OpenFolder, Some(Icon::Folder), words::open_folder(), false);
    if is_whole {
        items.insert(0, open);
    }
    actions(app, lane, b, y, &items);
    if !is_whole && app.asking(lane) == Asking::Nothing {
        b.buttons(y, Side::Right, &[open]);
    }
    b.end(y + BAR);

    let far = if is_over { 1.0 } else { part(done.last.compared_bytes, done.last.found_bytes) };
    let checked = checks && is_whole;
    let bar = Bar {
        copied: far,
        finished: far,
        alive: is_over,
        checked,
        wrong: is_over && !is_whole,
        ..Bar::NOTHING
    };
    b.band(bar, done.last.found_bytes);
    b.view.title = format!("{right} · {}", done.route.from);
}

/// The files that are not as they were, and why, and the ones that nobody knew about. Returns where
/// the next thing goes.
fn differences(found: &Audited, b: &mut Builder, mut y: f32) -> f32 {
    const HIGH: f32 = 24.0;
    let row = |b: &mut Builder, y: f32, path: &Path, why: &str| {
        let width = (b.width(why, Font::Small) + 1.0).min((RIGHT - MARGIN) * 0.6);
        let at = Rect::new(RIGHT - width, y + 3.0, width, 18.0);
        b.text(why, at, Font::Small, Tone::Soft, Align::Right);
        let right = RIGHT - if why.is_empty() { 0.0 } else { width + 14.0 };
        // The title already says what they are inside of.
        let rest: std::path::PathBuf = path.iter().skip(found.inside.iter().count()).collect();
        let path = if rest.as_os_str().is_empty() { path } else { &rest };
        // Without room for all of it, its name is what matters.
        let mut name = path.display().to_string();
        if b.width(&name, Font::Normal) > right - MARGIN {
            name = last_name(path);
        }
        b.line(name, y + 3.0, right, Font::Normal, Tone::Ink);
        y + HIGH
    };
    let and_more = |b: &mut Builder, y: f32, all: u64, shown: usize| {
        if all <= shown as u64 {
            return y;
        }
        let words = words::and_more(all - shown as u64);
        b.line(words, y + 3.0, RIGHT, Font::Small, Tone::Soft);
        y + HIGH
    };
    /// One more than what fits is shown, rather than saying that there is one more.
    fn fit(all: u64, most: usize) -> usize {
        if all <= most as u64 { most } else { most - 1 }
    }
    let wrong = found.wrong() - found.strange;
    if wrong > 0 {
        y += 6.0;
        let problems = found.findings.problems.iter().take(fit(wrong, WRONG));
        let shown = problems.len();
        for (path, why) in problems {
            y = row(b, y, path, &words::trouble::wrong(why));
        }
        y = and_more(b, y, wrong, shown);
        if found.strange > 0 {
            b.line(words::strange_lines(found.strange), y + 3.0, RIGHT, Font::Small, Tone::Soft);
            y += HIGH;
        }
        y += 6.0;
    }
    if found.extras > 0 {
        b.fill(Rect::new(MARGIN, y, RIGHT - MARGIN, 1.0), Paint::Rail);
        y += 6.0;
        b.line(words::others(found.extras), y + 3.0, RIGHT, Font::Small, Tone::Soft);
        y += HIGH;
        let extra = found.extra.iter().take(fit(found.extras, EXTRAS));
        let shown = extra.len();
        for it in extra {
            y = row(b, y, &it.path, if it.is_folder { words::a_folder() } else { "" });
        }
        y = and_more(b, y, found.extras, shown) + 6.0;
    }
    y
}

/// The copies that are waiting for somebody, when there is nothing else to show.
fn pending(app: &App, b: &mut Builder) {
    let title = Rect::new(MARGIN, 34.0, RIGHT - MARGIN, 20.0);
    let count = app.pending.len();
    b.text(words::pending_copies(count), title, Font::Title, Tone::Ink, Align::Left);
    b.line(words::safe_whenever(), 55.0, RIGHT, Font::Normal, Tone::Soft);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let mut y = 84.0;
    for (index, pending) in app.pending.iter().take(PENDING).enumerate() {
        pending_row(b, y, index, pending, now);
        y += 60.0;
    }
    if count > PENDING {
        let more = words::and_more((count - PENDING) as u64);
        b.line(more, y, RIGHT, Font::Small, Tone::Soft);
        y += 24.0;
    }
    let mut items = Vec::new();
    if app.pending.iter().filter(|pending| pending.is_here != Some(false)).count() > 1 {
        items.push((Button::PickUpAll, Some(Icon::GoOn), words::take_up_all(), true));
    }
    items.push((Button::ChooseFiles, Some(Icon::Files), words::copy_something_else(), false));
    actions(app, &app.lanes[0], b, y, &items);
    b.end(y + BAR);
}

fn pending_row(b: &mut Builder, y: f32, index: usize, pending: &Pending, now: u64) {
    let at = Rect::new(RIGHT + PAD - 30.0, y, 30.0, BAR);
    let button = Button::Forget(index);
    b.control(button, at, Kind::Flat, words::forget());
    b.sign(Icon::Close, at.x + 10.0, y + 11.0, 14.0, Tone::Soft);
    let mut right = at.x;
    if pending.is_here == Some(false) {
        let width = b.width(words::no_drive(), Font::Small) + 1.0;
        let words = Rect::new(right - PAD - width, y + 7.0, width, 18.0);
        b.text(words::no_drive(), words, Font::Small, Tone::Soft, Align::Right);
        right -= width + 2.0 * PAD;
    } else {
        let width = b.width(words::take_up(), Font::SmallStrong) + 1.0 + 18.0 + 2.0 * PAD;
        let at = Rect::new(right - width, y, width, BAR);
        let (button, name) = (Button::PickUp(index), words::take_up());
        b.control(button, at, Kind::Flat, name);
        let (x, y) = (at.x + PAD, y + 10.0);
        let (icon, tone, button) = (Icon::GoOn, Tone::Ink, Some(button));
        b.lit(icon, x, y, 12.0, tone, button);
        let words = Rect::new(x + 18.0, y - 3.0, width - 18.0 - 2.0 * PAD, 18.0);
        b.text(name, words, Font::SmallStrong, Tone::Ink, Align::Left);
        right -= width;
    }
    let route = format!("{} → {}", pending.route.from, pending.route.to);
    let mut detail = words::cut_short().to_owned();
    let mut far = 0.0;
    if let Some(reached) = pending.old.reached {
        detail = words::postponed_ago(now.saturating_sub(reached.at));
        if reached.total > 0 {
            far = part(reached.done, reached.total);
            detail = format!("{}. {detail}", words::copied(reached.done, reached.total));
            let at = Rect::new(right - 48.0, y + 7.0, 40.0, 18.0);
            b.text(percent(far), at, Font::Small, Tone::Soft, Align::Right);
            right -= 52.0;
        }
    }
    if pending.old.order.moves {
        detail = format!("{}. {detail}", words::to_move());
    }
    b.line(route, y + 7.0, right, Font::Strong, Tone::Ink);
    b.line(detail, y + 26.0, RIGHT, Font::Small, Tone::Soft);
    b.progress(y + 47.0, far, far, false, false);
}

/// A file arrives where there is another one: both of them side by side, and what sets them apart.
fn question(app: &App, lane: &Lane, b: &mut Builder) {
    const PICTURE: f32 = 56.0;
    const GAP: f32 = 16.0;
    let Panel::Question(question) = lane.panel() else { return };
    let title = Rect::new(MARGIN, BASE + 12.0, RIGHT - MARGIN, 20.0);
    b.text(words::exists(&question.name), title, Font::Title, Tone::Ink, Align::Left);
    let (age, weight) = (question.age(), question.weight());
    let both = [&question.arriving, &question.there];
    let moments = both.map(|it| it.modified.and_then(words::trouble::moment));
    let dated = both.iter().all(|it| it.modified.is_some());
    let difference = words::difference(age, weight, dated);
    b.line(difference, BASE + 33.0, RIGHT, Font::Normal, Tone::Ink);

    let half = (RIGHT - MARGIN - GAP) / 2.0;
    let room = half - PICTURE - 10.0;
    // The hour only matters if they are from the same day, or if there is room for it.
    let whole = moments.clone().map(|it| it.map(|(day, hour)| format!("{day} {hour}")));
    let fits = |words: &Option<String>| {
        let words = b.width(words.as_deref().unwrap_or(""), Font::Strong) + 1.0;
        words + tag_width(b, words::newest()) <= room
    };
    let days = moments.map(|it| it.map(|(day, _)| day));
    let dates = if days[0] == days[1] || whole.iter().all(fits) { whole } else { days };

    let top = BASE + 62.0;
    let sides = [
        (words::arrives(), true, Button::Skip, question.arriving.clone()),
        (words::is_there(), false, Button::Replace, question.there.clone()),
    ];
    for ((name, arrives, loses_with, found), date) in sides.into_iter().zip(dates) {
        let is_faded = app.over == Some((lane.id, loses_with));
        let x = if arrives { MARGIN } else { MARGIN + half + GAP };
        let at = Rect::new(x, top, PICTURE, PICTURE);
        b.fill(at, Paint::Panel);
        let portrait = Portrait { at: b.down(at), picture: found.picture, is_faded };
        b.view.portraits.push(portrait);
        let x = x + PICTURE + 10.0;
        let tone = |tone| if is_faded { Tone::Faded } else { tone };
        b.text(name, Rect::new(x, top, room, 18.0), Font::Normal, tone(Tone::Soft), Align::Left);
        let is_newest = age.is_some_and(|(newer, _)| newer == arrives);
        let is_largest = weight.is_some_and(|(bigger, _)| bigger == arrives);
        let rows = [
            (18.0, date.unwrap_or_default(), is_newest, words::newest()),
            (37.0, words::fine_size(found.size), is_largest, words::largest()),
        ];
        for (y, words, stands_out, tag) in rows {
            let y = top + y;
            let (font, ink) =
                if stands_out { (Font::Strong, Tone::Ink) } else { (Font::Normal, Tone::Soft) };
            let tag_room = if stands_out { tag_width(b, tag) } else { 0.0 };
            let width = (b.width(&words, font) + 1.0).min(room - tag_room);
            b.text(words, Rect::new(x, y, width, 19.0), font, tone(ink), Align::Left);
            if stands_out {
                let at = Rect::new(x + width + 6.0, y + 2.0, tag_room - 6.0, 16.0);
                b.fill(at, Paint::Accent(if is_faded { FADED } else { 1.0 }));
                b.text(tag, at, Font::Tag, Tone::OnAccent(is_faded), Align::Center);
            }
        }
    }

    let (outcome, tone) = match app.over.filter(|(id, _)| *id == lane.id).map(|(_, button)| button)
    {
        Some(Button::Replace) => (words::new_one_stays().to_owned(), Tone::Alert),
        Some(Button::Skip) if lane.is_moving_away() => {
            (words::nobody_moves().to_owned(), Tone::Soft)
        }
        Some(Button::Skip) => (words::old_one_stays().to_owned(), Tone::Soft),
        _ => {
            let name = Naming::ALL.iter().position(|&naming| naming == app.naming);
            let name = name.and_then(|at| question.names[at].as_deref());
            (words::both_stay(name), Tone::Soft)
        }
    };
    b.line(outcome, BASE + 129.0, RIGHT, Font::Small, tone);

    let y = BASE + 160.0;
    b.fill(Rect::new(0.0, y, WIDTH, BAR), Paint::Panel);
    let name = words::same_for_all();
    let width = b.width(name, Font::Small) + 1.0;
    let at = Rect::new(MARGIN, y, width + 22.0, BAR);
    let kind = Kind::Checkbox(lane.same_for_all);
    b.control(Button::SameForAll, at, kind, name);
    let at = Rect::new(MARGIN + 22.0, y + 7.0, width, 18.0);
    b.text(name, at, Font::Small, Tone::Ink, Align::Left);
    b.buttons(
        y,
        Side::Right,
        &[
            (Button::Skip, None, words::skip(), false),
            (Button::Replace, None, words::replace(), false),
            (Button::KeepBoth, None, words::keep_both(), true),
        ],
    );
    b.end(y + BAR);
}

/// With the space before it.
fn tag_width(b: &Builder, tag: &str) -> f32 {
    6.0 + b.width(tag, Font::Tag) + 1.0 + 8.0
}

/// The colors. All of them at once, so that choosing is only looking.
fn looks(app: &App, b: &mut Builder) {
    const FROM: f32 = 80.0;
    // The list of pending copies may be taller than the rest.
    let top = b.view.height - b.top;
    b.line(words::theme(), top + 16.0, FROM, Font::Small, Tone::Soft);
    let shades =
        Shade::ALL.map(|shade| (Button::Shade(shade), shade.name(), app.looks.shade == shade));
    b.choices(FROM, top + 9.0, &shades);
    b.line(words::color(), top + 56.0, FROM, Font::Small, Tone::Soft);
    let mut x = FROM;
    for accent in 0..ACCENTS.len() {
        let at = Rect::new(x, top + 49.0, BAR, BAR);
        let kind = Kind::Swatch(accent, app.looks.accent == accent);
        let name = accent_name(accent);
        b.control(Button::Accent(accent), at, kind, name);
        x += BAR;
    }
    let at = Rect::new(x + PAD, top + 56.0, 110.0, 18.0);
    b.text(accent_name(app.looks.accent), at, Font::Small, Tone::Ink, Align::Left);
    b.line(words::edge(), top + 96.0, FROM, Font::Small, Tone::Soft);
    let edges = [(true, words::thin_edge()), (false, words::no_edge())]
        .map(|(edge, name)| (Button::Edge(edge), name, app.looks.bare != edge));
    b.choices(FROM, top + 89.0, &edges);
    b.buttons(top + 89.0, Side::Right, &[(Button::LooksReady, None, words::ready(), true)]);
    b.end(top + 130.0);
}

/// The files: the ones in course, the ones that failed and the last ones to arrive.
fn detail(app: &App, lane: &Lane, b: &mut Builder) {
    let mut y = BASE + 10.0;
    let shot = match (&lane.sight, &lane.done) {
        (Some(sight), _) => &sight.now,
        (None, Some(done)) => &done.last,
        _ => return,
    };
    let is_going = lane.sight.is_some();
    if is_going {
        // The biggest ones, and always the same room, so that nothing jumps.
        let mut files: Vec<&Active> = shot.active.iter().filter(|it| is_watched(it)).collect();
        if files.is_empty() {
            files.extend(shot.active.iter().find(|file| file.doing != Doing::Waiting));
        }
        for place in 0..lane.bars {
            if let Some(file) = files.get(place) {
                active(b, y, file, lane.is_moving());
            }
            y += 40.0;
        }
    } else {
        for file in shot.halfway.iter().take(2) {
            active(b, y, file, false);
            y += 40.0;
        }
    }
    y = failures(lane, b, y);
    if let Some(list) = lane.list.as_ref().filter(|_| is_going) {
        let shown =
            Shown { active: &shot.active, moves: lane.is_moving_away(), alive: lane.is_moving() };
        let end = files(app, list, &shown, b, y);
        b.end(end);
        return;
    }
    let rows = shot.latest.len().min(LATEST);
    if rows > 0 {
        b.line(words::latest(), y, RIGHT, Font::Small, Tone::Soft);
        y += 22.0;
    }
    for place in 0..rows {
        let first = place == 0;
        let height = if first { 30.0 } else { 24.0 };
        if first {
            b.fill(Rect::new(0.0, y, WIDTH, height), Paint::Panel);
        }
        if let Some(file) = shot.latest.get(place) {
            let row = y + (height - 18.0) / 2.0;
            let (font, tone) = match place {
                0 => (Font::Strong, Tone::Ink),
                1 => (Font::Normal, Tone::Ink),
                _ => (Font::Normal, Tone::Soft),
            };
            let sign = if first { Tone::Accent } else { Tone::Soft };
            b.sign(Icon::Check, MARGIN, row + 4.0, 12.0, sign);
            let ago = words::ago(app.now.saturating_duration_since(file.at).as_secs());
            let at = Rect::new(RIGHT - 90.0, row, 90.0, 18.0);
            b.text(ago, at, Font::Small, Tone::Soft, Align::Right);
            let at = Rect::new(RIGHT - 180.0, row, 80.0, 18.0);
            b.text(words::size(file.size), at, Font::Small, Tone::Soft, Align::Right);
            let name = file.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let at = Rect::new(MARGIN + 20.0, row, RIGHT - 190.0 - MARGIN - 20.0, 18.0);
            b.text(name, at, font, tone, Align::Left);
        }
        y += height;
    }
    b.end(y + 10.0);
}

/// What else there is to know about the copy of a list.
struct Shown<'a> {
    active: &'a [Active],
    /// The originals go away.
    moves: bool,
    alive: bool,
}

/// What is going to be copied, to take something out. Returns where it ends.
fn files(app: &App, list: &List, shown: &Shown, b: &mut Builder, y: f32) -> f32 {
    const HIGH: f32 = 28.0;
    let top = y + 34.0;
    search(list, b, y);
    let has_folders = list.rows.iter().any(|row| matches!(row, Row::Item { is_folder: true, .. }));
    let lead = if has_folders { 18.0 } else { 0.0 };
    for (place, (index, row)) in
        list.rows.iter().enumerate().skip(list.first).take(ROWS).enumerate()
    {
        let at = Rect::new(0.0, top + HIGH * place as f32, WIDTH, HIGH);
        let indent = |depth: usize| MARGIN + 20.0 * depth.min(8) as f32;
        match row {
            &Row::Note { note, depth } => {
                let words = match note {
                    Note::Reading if !list.query.is_empty() => words::searching(),
                    Note::Reading => words::reading_folder(),
                    Note::Failed => words::cannot_read(),
                    Note::Empty => words::empty_folder(),
                    Note::NotFound => words::nothing_found(),
                    Note::More => words::more_by_name(),
                };
                let x = indent(depth) + if depth > 0 { lead } else { 0.0 };
                let at = Rect::new(x, at.y + 5.0, RIGHT - x, 18.0);
                b.text(words, at, Font::Small, Tone::Soft, Align::Left);
            }
            Row::Item { depth, .. } => {
                file(app, list, shown, b, at, (index, row), (indent(*depth), lead));
            }
        }
    }
    // Always some room, so that the window does not jump while a folder is being read.
    let high = HIGH * list.rows.len().clamp(3, ROWS) as f32;
    if let Some((size, start)) = list.window() {
        let track = Rect::new(WIDTH - 12.0, top, 12.0, high);
        let thumb = Rect::new(track.x + 3.0, top + high * start, 5.0, high * size);
        b.fill(
            thumb,
            Paint::Gray(if app.over == Some((b.copy, Button::Scroll)) { 1.0 } else { 0.5 }),
        );
        let (button, name) = (Button::Scroll, "");
        b.control(button, track, Kind::Plain, name);
        b.view.tracks.push((b.copy, b.down(track)));
    }
    top + high + 8.0
}

/// Where to type a name, and what was taken out so far.
fn search(list: &List, b: &mut Builder, y: f32) {
    let field = Rect::new(MARGIN, y, FIELD, 26.0);
    let has_words = !list.query.is_empty();
    let kind = Kind::Field(list.is_typing);
    // The cross is inside, but it is another button.
    let at = Rect { w: field.w - if has_words { 26.0 } else { 0.0 }, ..field };
    let name = words::search_list();
    b.control(Button::Search, at, kind, name);
    let room = field.w - 8.0 - 30.0;
    let inside = |w: f32| Rect::new(field.x + 8.0, y + 4.0, w, 18.0);
    let mut width = 0.0;
    if has_words {
        // The end is what is being typed.
        let mut words = list.query.as_str();
        while b.width(words, Font::Normal) > room {
            words = words.char_indices().nth(1).map_or("", |(at, _)| &words[at..]);
        }
        width = b.width(words, Font::Normal) + 1.0;
        b.text(words, inside(width), Font::Normal, Tone::Ink, Align::Left);
        let at = Rect::new(field.x + field.w - 26.0, y, 26.0, 26.0);
        let (button, name) = (Button::ClearSearch, words::clear_search());
        b.control(button, at, Kind::Flat, name);
        b.sign(Icon::Close, at.x + 8.0, y + 8.0, 14.0, Tone::Soft);
    } else if !list.is_typing {
        b.text(name, inside(room), Font::Normal, Tone::Soft, Align::Left);
    }
    if list.is_typing {
        b.fill(Rect::new(field.x + 8.0 + width, y + 5.0, 1.0, 16.0), Paint::Caret);
    }
    let out = list.unwanted.count_inside(std::path::Path::new(""));
    if list.ready > 0 {
        let words = words::take_out_some(list.ready);
        let width = b.width(&words, Font::SmallStrong) + 1.0 + 18.0 + 2.0 * PAD;
        let at = Rect::new(RIGHT + PAD - width, y, width, 26.0);
        let (button, name) = (Button::TakeOutChosen, words::take_out());
        b.control(button, at, Kind::Flat, name);
        let (x, y, button) = (at.x + PAD, y + 9.0, Some(button));
        let (icon, tone) = (Icon::Close, Tone::Ink);
        b.lit(icon, x, y, 12.0, tone, button);
        let at = Rect::new(x + 18.0, y - 5.0, width - 18.0 - 2.0 * PAD, 18.0);
        b.text(words, at, Font::SmallStrong, Tone::Ink, Align::Left);
    } else if out > 0 {
        let at =
            Rect::new(field.x + field.w + 12.0, y + 4.0, RIGHT - field.x - field.w - 12.0, 18.0);
        b.text(words::taken_out(out), at, Font::Small, Tone::Soft, Align::Right);
    }
}

fn file(
    app: &App,
    list: &List,
    shown: &Shown,
    b: &mut Builder,
    at: Rect,
    (index, row): (usize, &Row),
    (from, lead): (f32, f32),
) {
    let Row::Item { path, is_folder, is_open, size, .. } = row else { return };
    let (is_folder, middle) = (*is_folder, at.y + 5.0);
    let is_there = list.is_there(path, is_folder);
    let is_out = !is_there && list.unwanted.is_out(path);
    let mine =
        [Button::Row(index), Button::Fold(index), Button::TakeOut(index), Button::PutBack(index)];
    if list.is_chosen(path) {
        b.fill(at, Paint::Chosen);
    } else if app.over.is_some_and(|(copy, over)| copy == b.copy && mine.contains(&over)) {
        b.fill(at, Paint::Over);
    }
    let mut left = from - 4.0;
    if is_folder {
        let icon = if *is_open { Icon::Down } else { Icon::Right };
        let (button, name) = (Button::Fold(index), words::open_folder());
        let fold = Rect::new(from - 4.0, at.y, 22.0, at.h);
        b.control(button, fold, Kind::Plain, name);
        let (x, y, button) = (from, at.y + 8.0, Some(button));
        b.lit(icon, x, y, 12.0, Tone::Soft, button);
        left += 22.0;
    }
    let icon = match (is_there, is_folder) {
        (true, _) => Some((Icon::Check, Tone::Good)),
        (false, true) => Some((Icon::Folder, Tone::Soft)),
        (false, false) => None,
    };
    if let Some((icon, tone)) = icon {
        b.sign(icon, from + lead, at.y + 8.0, 12.0, tone);
    }
    let mut right = RIGHT + PAD - 10.0;
    let is_late = list.unwanted.is_over();
    if is_out && !is_late {
        let name = words::put_back();
        let width = b.width(name, Font::Small) + 1.0 + 2.0 * PAD;
        right -= width;
        let button = Button::PutBack(index);
        let place = Rect::new(right, at.y, width, at.h);
        b.control(button, place, Kind::Flat, name);
        let place = Rect::new(right + PAD, middle, width - 2.0 * PAD, 18.0);
        b.text(name, place, Font::Small, Tone::Ink, Align::Left);
    } else if list.can_go(row) {
        right -= 30.0;
        let button = Button::TakeOut(index);
        let name = if shown.moves { words::take_out_moving() } else { words::take_out() };
        let place = Rect::new(right, at.y, 30.0, at.h);
        b.control(button, place, Kind::Flat, name);
        let (x, y, button) = (right + 10.0, at.y + 9.0, Some(button));
        b.lit(Icon::Close, x, y, 14.0, Tone::Soft, button);
    } else {
        right -= 30.0;
    }
    let whole = Rect::new(left, at.y, right - left, at.h);
    let (button, kind) = (Button::Row(index), Kind::Plain);
    b.control(button, whole, kind, "");

    let is_it = |it: &&Active| it.relative.as_ref() == Some(path);
    let active =
        shown.active.iter().find(is_it).filter(|file| file.doing != Doing::Waiting && !is_out);
    let status = if is_out {
        if shown.moves { words::not_moved() } else { words::not_copied() }.to_owned()
    } else if let Some(file) = active {
        let done = if is_checking(file) { file.compared } else { file.copied };
        let doing = if shown.alive { words::doing(file.doing) } else { words::active_halfway() };
        format!("{doing}, {}", percent(part(done, file.size)))
    } else if is_folder {
        let tally = list.unwanted.tally(path);
        let out = list.unwanted.count_inside(path);
        let inside =
            (tally.files > 0).then(|| words::inside(tally.arrived, tally.files, tally.bytes));
        let out = (out > 0).then(|| words::taken_out(out));
        [inside, out].into_iter().flatten().collect::<Vec<_>>().join(", ")
    } else {
        words::size(*size)
    };
    let width = b.width(&status, Font::Small) + 1.0;
    let status_at = Rect::new(right - 8.0 - width, middle, width, 18.0);
    b.text(status, status_at, Font::Small, Tone::Soft, Align::Right);
    let name = if list.query.is_empty() {
        path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    } else {
        // Where it was found matters too.
        path.display().to_string()
    };
    let x = from + lead + 18.0;
    let room = (status_at.x - 14.0 - x).max(0.0);
    let width = (b.width(&name, Font::Normal) + 1.0).min(room);
    let tone = if is_out || is_there { Tone::Soft } else { Tone::Ink };
    b.text(name, Rect::new(x, middle, width, 18.0), Font::Normal, tone, Align::Left);
    if is_out {
        b.fill(Rect::new(x, middle + 9.0, width, 1.0), Paint::Gray(1.0));
    }
}

fn active(b: &mut Builder, y: f32, file: &Active, alive: bool) {
    let doing = match file.doing {
        _ if !alive && file.copied < file.size => words::active_halfway(),
        doing => words::doing(doing),
    };
    let done = if is_checking(file) { file.compared } else { file.copied };
    let mut right = RIGHT;
    if file.size > 0 {
        let at = Rect::new(RIGHT - 40.0, y, 40.0, 18.0);
        b.text(percent(part(done, file.size)), at, Font::SmallStrong, Tone::Ink, Align::Right);
        right -= 48.0;
    }
    let how = format!("{doing}, {}", words::part_of(done, file.size));
    let width = b.width(&how, Font::Small) + 1.0;
    let at = Rect::new(right - width, y, width, 18.0);
    b.text(how, at, Font::Small, Tone::Soft, Align::Right);
    let name = file.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    b.line(name, y, right - width - 14.0, Font::Normal, Tone::Ink);
    let (copied, compared) = (part(file.copied, file.size), part(file.compared, file.size));
    b.progress(y + 23.0, copied, compared, alive, is_checking(file));
}

fn is_checking(file: &Active) -> bool {
    matches!(file.doing, Doing::Checking | Doing::CheckingAgain)
}

/// Returns where the next thing goes.
fn failures(lane: &Lane, b: &mut Builder, y: f32) -> f32 {
    let troubles = lane.troubles();
    if troubles.all == 0 {
        return y;
    }
    let shown = if troubles.all as usize > FAILURES { FAILURES - 1 } else { FAILURES };
    let rows = troubles.list.len().min(shown);
    let more = troubles.all - rows as u64;
    let height = BAR + 24.0 * (rows as f32 + f32::from(more > 0)) + 6.0;
    b.fill(Rect::new(0.0, y, WIDTH, height), Paint::AlertBack);
    let retry_all: &'static str = words::retry_all();
    let mut items = vec![(Button::CopyList, None, words::copy_list(), false)];
    if troubles.retry_all == Retry::Now {
        items.push((Button::RetryAll, None, retry_all, true));
    }
    let (start, _) = b.buttons(y, Side::Right, &items);
    let moves = lane.is_moving_away() || lane.done.as_ref().is_some_and(|done| done.moves);
    let title =
        if moves { words::problems_moving(troubles.all) } else { words::problems(troubles.all) };
    b.line(title, y + 7.0, start, Font::Strong, Tone::Alert);
    let mut row = y + BAR;
    for (index, (failure, retry)) in troubles.list.iter().take(rows).enumerate() {
        let mut right = RIGHT;
        let words = match retry {
            Retry::No => "",
            Retry::Now => words::retry(),
            Retry::AtTheEnd => words::at_the_end(),
        };
        if !words.is_empty() {
            let width = b.width(words, Font::Small) + 1.0;
            right -= width;
            let tone = if *retry == Retry::Now { Tone::Ink } else { Tone::Soft };
            b.text(words, Rect::new(right, row + 3.0, width, 18.0), Font::Small, tone, Align::Left);
            if *retry == Retry::Now {
                let at = Rect::new(right - PAD, row, width + 2.0 * PAD, 24.0);
                let button = Button::Retry(index);
                b.control(button, at, Kind::Flat, words);
            }
            right -= PAD + 8.0;
        }
        let name = name(&failure.path);
        let wide = (b.width(name, Font::Normal) + 1.0).min((right - MARGIN) * 0.5);
        let at = Rect::new(MARGIN, row + 3.0, wide, 18.0);
        b.text(name, at, Font::Normal, Tone::Ink, Align::Left);
        let from = MARGIN + wide + 12.0;
        let at = Rect::new(from, row + 3.0, right - from, 18.0);
        b.text(failure.why.clone(), at, Font::Small, Tone::Alert, Align::Left);
        row += 24.0;
    }
    if more > 0 {
        b.line(words::and_more(more), row + 3.0, RIGHT, Font::Small, Tone::Soft);
    }
    y + height + 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::looks::Looks;
    use fiu_core::copy::Snapshot;
    use fiu_core::operation::Store;
    use fiu_lab::folder::Folder;
    use std::time::{Duration, Instant};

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

    fn measure(text: &str, font: Font) -> f32 {
        let each = if matches!(font, Font::Small | Font::SmallStrong) { 6.4 } else { 7.2 };
        text.chars().count() as f32 * each
    }

    fn press_first(app: &mut App, button: Button) {
        app.press((app.lanes[0].id, button), Instant::now());
    }

    #[track_caller]
    fn look(app: &App) -> View {
        let view = view(app, &measure);
        assert_tidy(&view);
        view
    }

    #[track_caller]
    fn until(app: &mut App, enough: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !enough(app) {
            assert!(start.elapsed() < Duration::from_secs(20), "it takes too long");
            std::thread::sleep(Duration::from_millis(5));
            app.tick(Instant::now());
            look(app);
        }
    }

    /// Without letting the copy go on, nor its question come back.
    #[track_caller]
    fn until_read(app: &mut App) {
        let start = Instant::now();
        while app.lanes[0].list.as_ref().unwrap().is_reading() {
            assert!(start.elapsed() < Duration::from_secs(20), "it takes too long");
            std::thread::sleep(Duration::from_millis(2));
            app.lanes[0].list.as_mut().unwrap().hear();
        }
    }

    #[test]
    fn only_what_was_checked_is_green() {
        let folder = Folder::new();
        std::fs::write(folder.join("photo.jpg"), vec![7; 2000]).unwrap();
        for (verify, name) in [(true, "checked"), (false, "not checked")] {
            let to = folder.join(name);
            std::fs::create_dir(&to).unwrap();
            let mut app = App::new(None, verify, Looks::default());
            app.bring(vec![folder.join("photo.jpg")], &to, false);
            until(&mut app, |app| !app.is_busy());
            let green = |app: &App| {
                let view = look(app);
                assert!(!view.bar.is_going());
                let words = view.texts.iter().any(|text| text.tone == Tone::Good);
                (view.bar.checked, words, view.signs.iter().any(|sign| sign.tone == Tone::Good))
            };
            assert_eq!(green(&app), (verify, verify, verify));
            app.lanes[0].stripped = 1;
            assert_eq!(green(&app), (verify, false, verify), "it is not whole");
            app.lanes[0].done.as_mut().unwrap().ending = Ending::WithTrouble;
            assert_eq!(green(&app), (false, false, false));
        }

        let mut now = Snapshot { found_bytes: 100, all_found: true, ..Snapshot::default() };
        (now.copied_bytes, now.confirmed_bytes) = (69, 30);
        assert!(!is_last_check(&now, true));
        now.copied_bytes = 70;
        assert!(is_last_check(&now, true) && !is_last_check(&now, false));
        now.all_found = false;
        assert!(!is_last_check(&now, true));
    }

    #[test]
    fn a_download_says_how_far_it_is() {
        let folder = Folder::new();
        let from = folder.join("trip.mp4");
        std::fs::write(&from, vec![7; 2000]).unwrap();
        let to = folder.join("to");
        std::fs::create_dir(&to).unwrap();
        std::fs::write(to.join("trip.mp4"), "another").unwrap();
        let mut app = App::new(None, true, Looks::default());
        app.bring(vec![from.clone()], &to, false);
        // It asks, and so it stays there.
        until(&mut app, |app| matches!(app.lanes[0].panel(), Panel::Question(_)));
        let lane = &mut app.lanes[0];
        lane.sight.as_mut().unwrap().question = None;
        let active = |doing| Active {
            path: from.clone(),
            relative: None,
            size: 6_200_000_000,
            copied: 0,
            compared: 0,
            doing,
            since: Instant::now(),
        };
        let mut now = Snapshot {
            found_files: 1,
            found_bytes: 6_200_000_000,
            all_found: true,
            away_bytes: 4_650_000_000,
            downloaded_bytes: 1_550_000_000,
            active: vec![active(Doing::Downloading)],
            ..Snapshot::default()
        };
        let mut seen = |now: &Snapshot| {
            app.lanes[0].numbers = now.clone();
            let view = look(&app);
            let has = |words: &str| view.texts.iter().any(|text| text.words == words);
            let part = view.bands[0].bar.downloaded;
            (has(&words::downloaded(1_550_000_000, 6_200_000_000)), has(&percent(0.25)), part)
        };
        assert_eq!(seen(&now), (true, true, Some(0.25)));
        now.active = vec![active(Doing::Copying)];
        assert_eq!(seen(&now), (false, false, None));

        // A drive that is still writing is not the same as one that does not answer.
        now.active = vec![active(Doing::Settling)];
        now.settling = true;
        let mut told = |now: &Snapshot| {
            app.lanes[0].numbers = now.clone();
            let view = look(&app);
            [words::settling(), words::not_answering()]
                .map(|words| view.texts.iter().any(|text| text.words == words))
        };
        assert_eq!(told(&now), [true, false]);
        now.silent = true;
        assert_eq!(told(&now), [false, true]);
    }

    #[test]
    fn what_a_check_says_fits_whatever_it_finds() {
        use crate::runner::Audit;
        use fiu_core::copy::audit::{Extra, Findings, Wrong};
        let folder = Folder::new();
        let from = folder.join("a folder with quite a long name, and then some more of it");
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join("a.txt"), "a").unwrap();
        let mut app = App::new(None, true, Looks::default());
        let has = |view: &View, words: &str| view.texts.iter().any(|text| text.words == words);
        let count =
            |view: &View, button| view.controls.iter().filter(|c| c.spot.1 == button).count();

        app.audit(Audit { folder: from.clone(), list: None });
        let name = from.file_name().unwrap().to_str().unwrap();
        assert!(has(&look(&app), &words::listing_that(name)));
        until(&mut app, |app| !app.is_busy());
        let made = look(&app);
        assert!(has(&made, &words::made_list(&format!("{name}.sha256"))));
        assert_eq!((count(&made, Button::Check), count(&made, Button::Detail)), (0, 0));
        assert!(!made.texts.iter().any(|text| text.tone == Tone::Good), "nothing was compared");

        let list = from.join(format!("{name}.sha256"));
        app.offer(list.clone(), false);
        assert!(has(&look(&app), words::looking_at_list()));
        until(&mut app, |app| app.offered.as_ref().unwrap().peek.is_some());
        let offer = look(&app);
        assert!(has(&offer, &words::about_list(1, true)) && offer.height == BASE);
        app.press((0, Button::CheckOffered), Instant::now());
        until(&mut app, |app| !app.is_busy());
        let good = look(&app);
        assert!(has(&good, words::same_as_before()) && good.height == BASE);
        assert!(good.bar.checked && !good.bar.wrong && !good.bar.is_going());

        // As many things as there can be.
        let path =
            |number| format!(r"some folder\and another one inside\a file {number}.jpg").into();
        let wrongs = [Wrong::Changed, Wrong::Missing, Wrong::Link, Wrong::Name];
        for (all, strange, extras) in [(1, 0, 0), (6, 2, 3), (7, 0, 4), (40, 1, 1_234_567)] {
            let problems = (0..all).map(|n| (path(n), wrongs[n % 4].clone())).collect();
            let extra = (0..extras.min(50)).map(|n| Extra { path: path(n), is_folder: n % 2 == 0 });
            let found = Audited {
                findings: Findings {
                    good: 9,
                    missing: all as u64,
                    problems,
                    ..Findings::default()
                },
                strange,
                extra: extra.collect(),
                extras: extras as u64,
                inside: "some folder".into(),
                list: None,
            };
            let done = app.lanes[0].done.as_mut().unwrap();
            done.ending = Ending::WithTrouble;
            done.report.as_mut().unwrap().found = Ok(found);
            let bad = look(&app);
            assert!(bad.bar.wrong && !bad.bar.checked);
            assert!(has(&bad, &words::not_as_listed(all as u64 + strange)));
            assert_eq!(has(&bad, &words::and_more(2)), all == 7);
            assert!(has(&bad, r"and another one inside\a file 0.jpg"), "without what is known");
            assert_eq!(has(&bad, &words::others(extras as u64)), extras > 0);
            for button in [Button::CopyList, Button::Check, Button::OpenFolder] {
                assert_eq!(count(&bad, button), 1);
            }
            // Nothing is written over anything else.
            let texts: Vec<_> = bad.texts.iter().filter(|text| !text.words.is_empty()).collect();
            for (i, a) in texts.iter().enumerate() {
                for b in &texts[i + 1..] {
                    let apart = a.at.x + a.at.w <= b.at.x
                        || b.at.x + b.at.w <= a.at.x
                        || a.at.y + a.at.h <= b.at.y
                        || b.at.y + b.at.h <= a.at.y;
                    assert!(apart, "{a:?} {b:?}");
                }
            }
        }
        let done = app.lanes[0].done.as_mut().unwrap();
        done.report.as_mut().unwrap().found = Err("no".into());
        assert!(has(&look(&app), words::could_not_check()));

        // While a copy is going on, the offer goes below it.
        let to = folder.join("to");
        std::fs::create_dir(&to).unwrap();
        std::fs::write(to.join("a.txt"), "another").unwrap();
        app.bring(vec![from.join("a.txt")], &to, false);
        until(&mut app, |app| matches!(app.lanes[0].panel(), Panel::Question(_)));
        let before = look(&app).height;
        app.offer(list, false);
        assert!(look(&app).height > before);
        until(&mut app, |app| app.offered.as_ref().unwrap().peek.is_some());
        app.press((0, Button::CheckOffered), Instant::now());
        let waiting = look(&app);
        assert!(waiting.texts.iter().any(|text| text.words.starts_with(&words::check_that(""))));
        press_first(&mut app, Button::Skip);
        until(&mut app, |app| !app.is_busy());
    }

    #[test]
    fn several_copies_fit_one_below_the_other() {
        let folder = Folder::new();
        let app = &mut App::new(Some(Store::at(folder.join("state"))), true, Looks::default());
        let has = |view: &View, words: &str| view.texts.iter().any(|text| text.words == words);
        for number in 0..9 {
            let to = folder.join(&format!("a place with a rather long name {number}"));
            std::fs::create_dir(&to).unwrap();
            // Each one asks, and so it stays there.
            for file in [folder.join("some file.txt"), to.join("some file.txt")] {
                std::fs::write(file, number.to_string()).unwrap();
            }
            app.bring(vec![folder.join("some file.txt")], &to, number == 1);
        }
        let asks = |app: &App, count: usize| {
            let lanes = app.lanes.iter().filter(|it| matches!(it.panel(), Panel::Question(_)));
            lanes.count() == count
        };
        until(app, |app| asks(app, 1));
        let one = look(app);
        assert!(has(&one, words::in_line()) && has(&one, &words::and_more(3)));
        assert_eq!(one.bands.len(), 1);
        until(app, |app| app.waits_for(&app.queue[1]).is_some());
        assert!(has(&look(app), &words::waits_for("some file.txt")));
        for button in [Button::Detail, Button::StartNow, Button::StartNow] {
            app.press((app.queue[0].id, button), Instant::now());
            look(app);
        }
        until(app, |app| asks(app, 3));
        let three = look(app);
        assert_eq!((three.bands.len(), app.queue.len()), (3, 6));
        assert!(has(&three, &words::at_once(3)) && has(&three, &words::queued(6)));
        assert!(three.title.contains(&words::at_once(3)), "{}", three.title);
        assert_eq!(three.bar.state, State::Asking);
        for over in 1..3 {
            app.press((app.lanes[over].id, Button::Skip), Instant::now());
        }
        until(app, |app| app.lanes.iter().filter(|lane| lane.is_busy()).count() == 1);
        let one = look(app);
        assert_eq!((one.bands.len(), one.bar.state), (3, State::Asking));
        assert!(!one.title.contains(words::done_unchecked()), "{}", one.title);
        // The question about closing is asked once, for all of them.
        app.press((0, Button::Close), Instant::now());
        let closing = look(app);
        let close = |it: &&Control| it.spot.1 == Button::KeepCopying;
        assert_eq!(closing.controls.iter().filter(close).count(), 1);
        app.press((app.lanes[0].id, Button::Postpone), Instant::now());
        until(app, |app| !app.is_busy());
        assert!(app.is_closing() && app.queue.is_empty());
        let app = App::new(Some(Store::at(folder.join("state"))), true, Looks::default());
        assert_eq!(app.pending.len(), 7);
    }

    #[test]
    fn everything_fits_in_every_state() {
        let folder = Folder::new();
        let (from, to) = (folder.join("some photos of a very long trip"), folder.join("to"));
        for path in [&from, &to] {
            std::fs::create_dir(path).unwrap();
        }
        let mut held = Vec::new();
        for number in 0..12 {
            let file = from.join(format!("a rather long name for a file {number}.jpg"));
            std::fs::write(&file, vec![7; 2000]).unwrap();
            if number % 2 == 0 {
                held.push(std::fs::File::options().append(true).open(file).unwrap());
            }
        }
        std::fs::write(folder.join("loose.txt"), "loose").unwrap();
        std::fs::write(to.join("loose.txt"), "mine").unwrap();
        let store = || Some(Store::at(folder.join("state")));
        let mut app = App::new(store(), true, Looks::default());
        assert_eq!(look(&app).height, BASE);
        app.moves = true;
        assert_eq!(look(&app).height, BASE);
        app.moves = false;
        app.is_dressing = true;
        assert!(look(&app).height > BASE);
        app.is_dressing = false;

        app.bring(vec![folder.join("loose.txt"), from.clone()], &to, false);
        press_first(&mut app, Button::Detail);
        look(&app);
        until(&mut app, |app| matches!(app.lanes[0].panel(), Panel::Question(_)));
        // The list of files, in all the ways that it can be. The question goes first on the screen.
        let sight = app.lanes[0].sight.as_mut().unwrap();
        let question = sight.question.take();
        until_read(&mut app);
        let has = |view: &View, words: &str| view.texts.iter().any(|text| text.words == words);
        let list = look(&app);
        assert!(has(&list, words::search_list()) && has(&list, "loose.txt"));
        let folder_row = |app: &App| {
            let rows = &app.lanes[0].list.as_ref().unwrap().rows;
            rows.iter().position(|row| matches!(row, Row::Item { is_folder: true, .. })).unwrap()
        };
        let row = folder_row(&app);
        press_first(&mut app, Button::Fold(row));
        app.lanes[0].sight.as_mut().unwrap().question = None;
        until_read(&mut app);
        let list = look(&app);
        assert!(!list.tracks.is_empty(), "it does not fit, and there is a scroll bar");
        for button in [Button::TakeOut(1), Button::Row(2), Button::Search, Button::Row(3)] {
            press_first(&mut app, button);
            app.lanes[0].sight.as_mut().unwrap().question = None;
            app.over = Some((app.lanes[0].id, button));
            look(&app);
        }
        app.over = None;
        assert!(has(&look(&app), words::put_back()) && has(&look(&app), words::not_copied()));
        assert!(has(&look(&app), &words::take_out_some(1)));
        press_first(&mut app, Button::PutBack(1));
        app.lanes[0].sight.as_mut().unwrap().question = None;
        let list = app.lanes[0].list.as_mut().unwrap();
        list.is_typing = true;
        list.seek("a rather long name, longer than the place where it is being typed".into());
        look(&app);
        until_read(&mut app);
        assert!(has(&look(&app), words::nothing_found()));
        press_first(&mut app, Button::ClearSearch);
        app.lanes[0].sight.as_mut().unwrap().question = question;
        let was = app.lanes[0].numbers.clone();
        (app.lanes[0].numbers.leaving, app.lanes[0].numbers.found_files) = (true, 1_234_567);
        app.lanes[0].numbers.removed_files = 1_234_566;
        let leaving = look(&app);
        assert!(leaving.texts.iter().any(|text| text.words == words::checking_again()));
        app.lanes[0].numbers = was;
        let press = |app: &mut App, button| {
            press_first(app, button);
            look(app)
        };
        until(&mut app, |app| app.lanes[0].troubles().all == 6);
        press(&mut app, Button::Retry(0));
        for button in [Button::Close, Button::KeepCopying, Button::Stop, Button::KeepCopying] {
            press(&mut app, button);
        }
        press(&mut app, Button::Skip);
        until(&mut app, |app| !app.is_busy());
        let open = look(&app);
        assert!(open.texts.iter().any(|text| text.words == words::problems(5 + 1)));
        assert!(open.texts.iter().any(|text| text.words == words::and_more(3)));
        // As if it had been moving them.
        for (renamed, removed) in [(false, 0), (false, 3), (true, 0)] {
            let done = app.lanes[0].done.as_mut().unwrap();
            (done.moves, done.renamed, done.last.removed_files) = (true, renamed, removed);
            for ending in [Ending::WithTrouble, Ending::Stopped, Ending::Whole] {
                app.lanes[0].done.as_mut().unwrap().ending = ending;
                look(&app);
            }
        }
        press(&mut app, Button::Detail);

        // Several pending ones, more than there is room for.
        for number in 0..7 {
            std::fs::create_dir(folder.join(&format!("to {number}"))).unwrap();
            std::fs::write(folder.join(&format!("to {number}/loose.txt")), "mine").unwrap();
            app.bring(vec![folder.join("loose.txt")], &folder.join(&format!("to {number}")), false);
            until(&mut app, |app| matches!(app.lanes[0].panel(), Panel::Question(_)));
            press(&mut app, Button::Postpone);
            until(&mut app, |app| !app.is_busy());
        }
        assert_eq!(app.lanes[0].done.as_ref().unwrap().ending, Ending::Postponed);
        press(&mut app, Button::Forget(0));
        press(&mut app, Button::KeepPending);
        press(&mut app, Button::Pending);
        let app = &mut App::new(store(), true, Looks::default());
        let list = look(app);
        assert!(list.texts.iter().any(|text| text.words == words::and_more(3)), "{}", list.height);
        app.pending[1].is_here = Some(false);
        look(app);
        app.is_dressing = true;
        assert!(look(app).height > list.height);
    }
}
