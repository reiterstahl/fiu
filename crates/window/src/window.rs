//! The window itself: it hears from Windows, tells the app, and puts the drawing on the screen.

use crate::app::{App, Button, Effect, Spot};
use crate::canvas::Canvas;
use crate::list::{self, Keys, ROWS};
use crate::looks::{ACCENTS, Shade, readable};
use crate::pace::Speed;
use crate::paint::{DARK, LIGHT, Motion, OLED, Scene, Theme, Touch, paint};
use crate::runner::Audit;
use crate::view::{Align, Font, View, WIDTH, view};
use crate::visit::{Goodbye, Step, Visit};
use crate::{system, words};
use fiu_core::copy::Naming;
use fiu_core::copy::audit::EXTENSION;
use fiu_core::operation::Store;
use std::cell::RefCell;
use std::ffi::{OsString, c_void};
use std::mem;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    COLORREF, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
    RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, GdiFlush,
    GetTextExtentPoint32W, GetTextFaceW, HBITMAP, HDC, HFONT, InvalidateRect, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_A, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP, VK_V,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Owned, PCWSTR, w};

const CLASS: PCWSTR = w!("FiuWindow");
const TICK: usize = 1;
/// While something moves on the screen.
const LIVELY: u32 = 16;
/// While it is only waiting, or nobody sees it.
const SLOW: u32 = 200;
/// While only the time goes by.
const LAZY: u32 = 1000;
/// While it may end before anybody has to see it.
const QUICK: u32 = 30;
/// Something arrived from another window of Fiu.
const INBOX: u32 = WM_APP;
/// To recognise what other copies of this program send.
const FILES: usize = 0x0046_4955;
/// The same, on behalf of the Explorer.
const VISIT: usize = FILES + 1;
/// Together with one of those: to move them.
const MOVES: usize = 1 << 24;

const MENU_FILES: usize = 1;
const MENU_FOLDER: usize = 2;
const MENU_VERIFY: usize = 3;
const MENU_EXPLORER: usize = 4;
const MENU_LOOKS: usize = 5;
const MENU_LEAVE: usize = 6;
const MENU_SUMS: usize = 20;
const MENU_CHECK: usize = 21;
const MENU_MAKE: usize = 22;
/// The first of the ways to name. There are only a few.
const MENU_NAMING: usize = 7;
/// How long after moving the mouse over the window somebody is still using it.
const ATTENTION: Duration = Duration::from_secs(3);

struct Window {
    handle: HWND,
    app: App,
    view: View,
    /// How each copy moves on the screen.
    motions: Vec<(u64, Motion)>,
    /// The person asked Windows for less movement.
    calm: bool,
    touch: Touch,
    /// Whether the mouse was already asked to say when it leaves.
    followed: bool,
    /// When and where it last moved. Windows also says it when nobody moved it.
    mouse: (Instant, (i32, i32)),
    dark: bool,
    /// Whether Windows cuts the corners of the window.
    is_round: bool,
    scale: f32,
    fonts: Fonts,
    surface: Option<Surface>,
    taskbar: Option<system::Taskbar>,
    last_tick: Instant,
    /// The timer that is running.
    pace: Option<u32>,
    blocking_shutdown: bool,
    inbox: Vec<Request>,
    /// While it is here only because the Explorer called it.
    visit: Option<Visit>,
    goodbye: Goodbye,
    /// Its menu is open.
    in_menu: bool,
    /// What the wheel turned without being enough for a row.
    wheel: i32,
    /// The first half of a letter that takes two.
    half: Option<u16>,
    /// It is being destroyed.
    gone: bool,
}

/// What comes from the command line, from here or from another window.
struct Request {
    /// Instead of copying them.
    moves: bool,
    files: Vec<PathBuf>,
    to: Option<PathBuf>,
    /// Whether it comes from the Explorer, and not from somebody who opened Fiu.
    visit: bool,
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

/// Some calls to Windows come back here before they end. The second one finds the state taken, and
/// lets Windows do what it usually does.
fn with<T>(work: impl FnOnce(&mut Window) -> T) -> Option<T> {
    WINDOW.with(|window| window.try_borrow_mut().ok()?.as_mut().map(work))
}

struct Fonts {
    /// Only to measure.
    dc: HDC,
    list: [HFONT; 6],
}

impl Fonts {
    fn new(scale: f32) -> Self {
        // SAFETY: the texts live through the calls, and `Drop` deletes what is created here.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let modern = w!("Segoe UI Variable Text");
            let make = |name: PCWSTR, size: f32, weight: i32| {
                CreateFontW(
                    -(size * scale).round() as i32,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    if scale < 1.5 { CLEARTYPE_QUALITY } else { ANTIALIASED_QUALITY },
                    0,
                    name,
                )
            };
            // Windows 10 does not have it, and would choose any other.
            let probe = make(modern, 13.0, 400);
            let before = SelectObject(dc, probe.into());
            let mut face = [0_u16; 64];
            let length = GetTextFaceW(dc, Some(&mut face)).max(1) as usize;
            SelectObject(dc, before);
            _ = DeleteObject(probe.into());
            let is_there = face[..length - 1] == *modern.as_wide();
            let name = if is_there { modern } else { w!("Segoe UI") };
            let list =
                [(13.0, 400), (13.0, 600), (14.0, 600), (12.0, 400), (12.0, 600), (11.0, 600)]
                    .map(|(size, weight)| make(name, size, weight));
            Self { dc, list }
        }
    }

    fn get(&self, font: Font) -> HFONT {
        self.list[font as usize]
    }

    fn measure(&self, text: &str, font: Font, scale: f32) -> f32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        // SAFETY: the device and the font are ours, and the slice knows its length.
        unsafe {
            let before = SelectObject(self.dc, self.get(font).into());
            _ = GetTextExtentPoint32W(self.dc, &text, &mut size);
            SelectObject(self.dc, before);
        }
        size.cx as f32 / scale
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        // SAFETY: they are ours, and nothing has them selected.
        unsafe {
            _ = DeleteDC(self.dc);
            self.list.iter().for_each(|&font| _ = DeleteObject(font.into()));
        }
    }
}

/// An image in memory where everything is drawn before showing it.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    pixels: *mut u32,
    width: usize,
    height: usize,
}

impl Surface {
    fn new(width: usize, height: usize) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative: from top to bottom.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        // SAFETY: the description lives through the call, and `Drop` deletes what is created here.
        unsafe {
            let bitmap =
                CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            Some(Self { dc, bitmap, pixels: pixels.cast(), width, height })
        }
    }

    fn canvas(&mut self) -> Canvas<'_> {
        // SAFETY: Windows gave this memory for exactly these many pixels, it lives as long as the
        // bitmap, and only this thread touches it. `GdiFlush` ends what Windows had halfway.
        let pixels = unsafe {
            _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.pixels, self.width * self.height)
        };
        Canvas { pixels, width: self.width, height: self.height }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: both are ours, and nobody uses them again.
        unsafe {
            _ = DeleteDC(self.dc);
            _ = DeleteObject(self.bitmap.into());
        }
    }
}

impl Window {
    fn theme(&self) -> &'static Theme {
        match (self.app.looks.shade, self.dark) {
            (Shade::Oled, _) => &OLED,
            (Shade::Dark, _) | (Shade::Windows, true) => &DARK,
            (Shade::Light, _) | (Shade::Windows, false) => &LIGHT,
        }
    }

    fn look_again(&mut self) {
        let (fonts, scale) = (&self.fonts, self.scale);
        self.app.over = self.touch.over.or(self.touch.focus);
        self.view = view(&self.app, &|text, font| fonts.measure(text, font, scale));
        let is_there = |spot: &Spot| self.view.controls.iter().any(|c| c.spot == *spot);
        self.touch.focus = self.touch.focus.filter(is_there);
        self.touch.pressed = self.touch.pressed.filter(is_there);
        // The same places as the view, in the same order.
        let mut motions = mem::take(&mut self.motions);
        for band in &self.view.bands {
            let known = motions.iter().position(|(copy, _)| *copy == band.copy);
            let motion = known.map_or_else(|| Motion::new(self.calm), |at| motions.remove(at).1);
            self.motions.push((band.copy, motion));
        }
    }

    /// The whole drawing, on the image in memory.
    fn draw(&mut self) -> Option<&Surface> {
        let size = |length: f32| (length * self.scale).round() as usize;
        let (width, height) = (size(WIDTH), size(self.view.height));
        if self.surface.as_ref().is_none_or(|s| (s.width, s.height) != (width, height)) {
            self.surface = None;
            self.surface = Surface::new(width, height);
        }
        let theme = self.theme();
        let accent = readable(ACCENTS[self.app.looks.accent], theme.background);
        let surface = self.surface.as_mut()?;
        let mut canvas = surface.canvas();
        let scene = Scene {
            view: &self.view,
            theme,
            accent,
            motions: self
                .motions
                .iter()
                .map(|(copy, motion)| (motion, self.app.lane(*copy).map(|lane| &lane.pace)))
                .collect(),
            touch: self.touch,
            scale: self.scale,
            edge: (!self.app.looks.bare).then_some(if self.is_round {
                8.0 * self.scale
            } else {
                0.0
            }),
        };
        paint(&mut canvas, &scene);
        for text in &self.view.texts {
            if text.words.is_empty() {
                continue;
            }
            let color = theme.tone(text.tone, accent);
            let at = text.at.scaled(self.scale);
            let mut place = RECT {
                left: at.x.round() as i32,
                top: at.y.round() as i32,
                right: (at.x + at.w).ceil() as i32,
                bottom: (at.y + at.h).round() as i32,
            };
            let align = match text.align {
                Align::Left => DT_LEFT,
                Align::Center => DT_CENTER,
                Align::Right => DT_RIGHT,
            };
            let format = align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
            let mut words: Vec<u16> = text.words.encode_utf16().collect();
            let [_, r, g, b] = color.0.to_be_bytes();
            // SAFETY: the device and the font are ours, and the slice knows its length.
            unsafe {
                let before = SelectObject(surface.dc, self.fonts.get(text.font).into());
                SetTextColor(surface.dc, COLORREF(u32::from_le_bytes([r, g, b, 0])));
                DrawTextW(surface.dc, &mut words, &mut place, format);
                SelectObject(surface.dc, before);
            }
        }
        // Windows mixes the frame with the first rows, and there it does look at how opaque it is.
        surface.canvas().pixels.iter_mut().for_each(|pixel| *pixel |= 0xFF00_0000);
        Some(surface)
    }

    fn button_at(&self, x: i32, y: i32) -> Option<Spot> {
        let (x, y) = (x as f32 / self.scale, y as f32 / self.scale);
        self.view.controls.iter().find(|c| c.at.contains(x, y)).map(|c| c.spot)
    }

    fn tick(&mut self) -> Vec<Effect> {
        let now = Instant::now();
        let effects = self.app.tick(now);
        self.look_again();
        let passed = now.duration_since(mem::replace(&mut self.last_tick, now));
        for (band, (_, motion)) in self.view.bands.iter().zip(&mut self.motions) {
            let pace = self.app.lane(band.copy).map(|lane| lane.pace.speed());
            let (Speed::Copying(speed) | Speed::Checking(speed)) =
                pace.unwrap_or(Speed::Copying(0.0));
            motion.advance(&band.bar, speed, passed);
        }
        effects
    }

    /// Whether it has to show up, or to leave.
    fn visit(&mut self) -> Step {
        let now = Instant::now();
        // SAFETY: the window is ours. While one of its dialogs is open, it is disabled.
        let is_enabled = unsafe { IsWindowEnabled(self.handle) }.as_bool();
        if !self.inbox.is_empty() || self.in_menu || !is_enabled {
            self.goodbye = Goodbye::default();
            return Step::Stay;
        }
        // A mouse that was left there is not somebody looking.
        let looked_at = self.followed && now.duration_since(self.mouse.0) < ATTENTION;
        match &mut self.visit {
            Some(visit) => visit.step(&self.app, looked_at, now),
            None if self.goodbye.is_over(&self.app, looked_at, now) => Step::Leave,
            None => Step::Stay,
        }
    }

    fn is_hidden(&self) -> bool {
        self.visit.as_ref().is_some_and(Visit::is_hidden)
    }

    /// The timer it needs now.
    fn wanted_pace(&self) -> Option<u32> {
        // SAFETY: the window is ours.
        let minimized = unsafe { IsIconic(self.handle) }.as_bool();
        let mut bands = self.view.bands.iter().zip(&self.motions);
        let moving = bands.any(|(band, (_, motion))| motion.is_moving(&band.bar))
            || self.app.is_moving() && !self.calm;
        if self.is_hidden() {
            return Some(QUICK);
        }
        let may_leave = self.app.leaves && (self.visit.is_some() || self.app.is_settled());
        let is_reading = self.app.is_reading();
        match (self.app.is_busy() || may_leave, moving && !minimized) {
            _ if is_reading && !minimized => Some(QUICK),
            (_, true) => Some(LIVELY),
            (true, false) => Some(SLOW),
            _ if self.app.is_looking() => Some(SLOW),
            // Only to say how long ago something was.
            _ if self.app.has_clock() && !minimized => Some(LAZY),
            (false, false) => None,
        }
    }

    fn next_focus(&mut self, back: bool) {
        // The arrows go through the rows of the list, and not this.
        let is_stop = |(_, button): &Spot| {
            !matches!(
                button,
                Button::Row(_) | Button::Fold(_) | Button::TakeOut(_) | Button::Scroll
            )
        };
        let buttons: Vec<Spot> =
            self.view.controls.iter().map(|c| c.spot).filter(is_stop).collect();
        let now = buttons.iter().position(|b| Some(*b) == self.touch.focus);
        let next = match (now, back) {
            (None, false) => 0,
            (None, true) => buttons.len() - 1,
            (Some(i), false) => (i + 1) % buttons.len(),
            (Some(i), true) => (i + buttons.len() - 1) % buttons.len(),
        };
        self.touch.focus = buttons.get(next).copied();
    }

    fn key(&mut self, key: VIRTUAL_KEY) -> Vec<Effect> {
        // SAFETY: it only asks about the keyboard.
        let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) } < 0;
        let keys = Keys { control: held(VK_CONTROL), shift: held(VK_SHIFT) };
        if self.key_for_list(key, keys) {
            return Vec::new();
        }
        let find = |button| self.view.controls.iter().map(|c| c.spot).find(|it| it.1 == button);
        let button = match key {
            VK_TAB => {
                self.next_focus(held(VK_SHIFT));
                None
            }
            VK_RETURN | VK_SPACE if self.touch.focus.is_some() => self.touch.focus,
            VK_SPACE => {
                // All of them stop, and if all of them are stopped, they go on.
                let all = |button| {
                    let spots = self.view.controls.iter().map(|c| c.spot);
                    spots.filter(|spot| spot.1 == button).collect::<Vec<_>>()
                };
                let pauses = all(Button::Pause);
                let spots = if pauses.is_empty() { all(Button::GoOn) } else { pauses };
                for spot in spots {
                    self.app.press(spot, Instant::now());
                }
                None
            }
            VK_ESCAPE => {
                self.touch.focus = None;
                let answers = [
                    Button::KeepCopying,
                    Button::KeepPending,
                    Button::LeaveOffered,
                    Button::LooksReady,
                ];
                answers.into_iter().find_map(find)
            }
            _ => None,
        };
        match button {
            Some(button) => self.app.press(button, Instant::now()),
            None => Vec::new(),
        }
    }
}

impl Window {
    /// Whether the list of files took that key.
    fn key_for_list(&mut self, key: VIRTUAL_KEY, keys: Keys) -> bool {
        let Some(list) = self.app.shown_list() else { return false };
        if keys.control && key == VK_F {
            list.is_typing = true;
        } else if list.is_typing {
            match key {
                VK_ESCAPE if !list.query.is_empty() => list.seek(String::new()),
                VK_ESCAPE | VK_RETURN => list.is_typing = false,
                VK_DOWN => {
                    list.is_typing = false;
                    list.step(list::Step::First, Keys::default());
                }
                VK_TAB => {
                    list.is_typing = false;
                    return false;
                }
                // The letter that comes with it is what counts.
                _ => {}
            }
            return true;
        } else {
            let step = match key {
                VK_UP => list::Step::By(-1),
                VK_DOWN => list::Step::By(1),
                VK_PRIOR => list::Step::By(-(ROWS as isize)),
                VK_NEXT => list::Step::By(ROWS as isize),
                VK_HOME => list::Step::First,
                VK_END => list::Step::Last,
                VK_LEFT | VK_RIGHT => {
                    list.open_or_close(key == VK_RIGHT);
                    return true;
                }
                VK_DELETE => {
                    list.take_out_chosen();
                    return true;
                }
                VK_A if keys.control => {
                    list.choose_all();
                    return true;
                }
                _ => return false,
            };
            list.step(step, keys);
        }
        self.touch.focus = None;
        true
    }

    /// A letter, for the search.
    fn letter(&mut self, unit: u16) {
        let units = match (self.half.take(), unit) {
            (_, 0xD800..0xDC00) => {
                self.half = Some(unit);
                return;
            }
            (Some(half), 0xDC00..0xE000) => vec![half, unit],
            _ => vec![unit],
        };
        let Some(list) = self.app.shown_list().filter(|list| list.is_typing) else { return };
        let mut query = list.query.clone();
        match unit {
            // Backspace, and the same with Ctrl.
            0x08 => _ = query.pop(),
            0x7F => query.clear(),
            0..0x20 => return,
            _ => query += &String::from_utf16_lossy(&units),
        }
        list.seek(query);
    }

    /// The mouse on the scroll bar, at that height of the window.
    fn drag(&mut self, copy: u64, y: i32, begins: bool) {
        let y = y as f32 / self.scale;
        let track = self.view.tracks.iter().find(|(whose, _)| *whose == copy).map(|it| it.1);
        if let (Some(track), Some(list)) = (track, self.app.shown_list_of(copy)) {
            list.drag((y - track.y) / track.h, begins);
        }
    }
}

/// After anything that may have changed something. Nothing here may hold the state, because Windows
/// calls back.
fn update(handle: HWND, effects: Vec<Effect>) {
    let changes = with(|window| {
        window.look_again();
        let pace = window.wanted_pace();
        let timer = (pace != window.pace).then_some(pace);
        window.pace = pace;
        let busy = window.app.is_copying();
        let block = (busy != window.blocking_shutdown).then_some(busy);
        window.blocking_shutdown = busy;
        let height = (window.view.height * window.scale).round() as i32;
        let width = (WIDTH * window.scale).round() as i32;
        (timer, block, width, height, HSTRING::from(&window.view.title))
    });
    let Some((timer, block, width, height, title)) = changes else { return };
    // SAFETY: the window is ours, and everything passed lives through each call.
    unsafe {
        match timer {
            Some(Some(every)) => _ = SetTimer(Some(handle), TICK, every, None),
            Some(None) => _ = KillTimer(Some(handle), TICK),
            None => {}
        }
        match block {
            Some(true) => {
                _ = ShutdownBlockReasonCreate(handle, &HSTRING::from(words::shutdown()));
            }
            Some(false) => _ = ShutdownBlockReasonDestroy(handle),
            None => {}
        }
        let mut now = RECT::default();
        _ = GetWindowRect(handle, &mut now);
        if (now.right - now.left, now.bottom - now.top) != (width, height)
            && !IsIconic(handle).as_bool()
        {
            grow(handle, now, width, height);
        }
        let mut before = vec![0; title.len() + 2];
        let length = GetWindowTextW(handle, &mut before) as usize;
        if before[..length] != *title {
            _ = SetWindowTextW(handle, &title);
        }
        _ = InvalidateRect(Some(handle), None, false);
    }
    with(|window| {
        if let Some(taskbar) = &mut window.taskbar {
            taskbar.show(handle, &window.view.bar);
        }
    });
    for effect in effects {
        perform(handle, effect);
    }
}

/// Changes the size without leaving anything below the end of the screen.
fn grow(handle: HWND, now: RECT, width: i32, height: i32) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the window is ours, and the structure says its size.
    unsafe {
        let monitor = MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST);
        let known = GetMonitorInfoW(monitor, &mut screen).as_bool();
        let lowest = if known { screen.rcWork.bottom - height } else { now.top };
        let top = now.top.min(lowest.max(screen.rcWork.top));
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        _ = SetWindowPos(handle, None, now.left, top, width, height, flags);
    }
}

fn perform(handle: HWND, effect: Effect) {
    match effect {
        Effect::Choose { folder } => {
            let files = system::choose(handle, folder);
            let moves = with(|window| window.app.moves) == Some(true);
            if !files.is_empty() {
                // Whoever chooses a list here wants to copy it.
                perform(handle, Effect::AskDestination { files, moves });
            }
        }
        Effect::AskFolderOf(list) => {
            if let Some(folder) = system::choose_folder(handle, true) {
                audit(handle, Audit { folder, list: Some(list) });
            }
        }
        Effect::AskDestination { files, moves } => {
            if let Some(folder) = system::choose_destination(handle, moves) {
                with(|window| window.app.bring(files, &folder, moves));
                update(handle, Vec::new());
            }
        }
        Effect::Menu => menu(handle),
        // SAFETY: the window is ours.
        Effect::Minimize => unsafe { _ = ShowWindow(handle, SW_MINIMIZE) },
        Effect::Open(folder) => system::open(handle, &folder),
        Effect::CopyText(text) => system::copy_text(handle, &text),
        Effect::Wear(looks) => {
            system::save_looks(looks);
            dress(handle);
        }
        // SAFETY: the window is ours, and the structure says its size.
        Effect::CallAttention => unsafe {
            if GetForegroundWindow() != handle && IsWindowVisible(handle).as_bool() {
                _ = FlashWindowEx(&FLASHWINFO {
                    cbSize: size_of::<FLASHWINFO>() as u32,
                    hwnd: handle,
                    dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                    uCount: 3,
                    dwTimeout: 0,
                });
            }
        },
        Effect::Exit => {
            // Something that has just arrived is not left without an answer.
            let leave = |window: &mut Window| {
                window.gone = window.inbox.is_empty();
                window.gone
            };
            if with(leave) == Some(true) {
                // SAFETY: the window is ours.
                unsafe { _ = DestroyWindow(handle) };
            }
        }
    }
}

fn audit(handle: HWND, audit: Audit) {
    with(|window| window.app.audit(audit));
    update(handle, Vec::new());
}

fn is_list(file: &Path) -> bool {
    file.extension().is_some_and(|it| it.eq_ignore_ascii_case(EXTENSION))
}

fn receive(handle: HWND, request: Request) {
    let Request { files, to, moves, visit } = request;
    if !visit {
        stay(handle);
    }
    match to {
        _ if files.is_empty() => {}
        Some(folder) => {
            with(|window| window.app.bring(files, &folder, moves));
            update(handle, Vec::new());
        }
        None => match &files[..] {
            // It may be to check its files, and not to copy it.
            [list] if !moves && is_list(list) => {
                with(|window| window.app.offer(list.clone(), false));
                update(handle, Vec::new());
            }
            _ => perform(handle, Effect::AskDestination { files, moves }),
        },
    }
}

/// What was copied or cut in the Explorer.
fn paste(handle: HWND) {
    let (files, were_cut) = system::copied_files(handle);
    let moves = were_cut || with(|window| window.app.moves) == Some(true);
    receive(handle, Request { files, to: None, moves, visit: false });
}

/// Somebody wants the window: it is no longer here only because of the Explorer.
fn stay(handle: HWND) {
    if with(|window| window.visit.take().is_some_and(|visit| visit.is_hidden())) == Some(true) {
        // SAFETY: the window is ours.
        unsafe {
            _ = ShowWindow(handle, SW_SHOWNORMAL);
            _ = SetForegroundWindow(handle);
        }
    }
}

fn menu(handle: HWND) {
    stay(handle);
    let state = |window: &mut Window| {
        let app = &window.app;
        (app.verify, app.sums, app.leaves, app.naming, window.scale)
    };
    let Some((verify, sums, leaves, naming, scale)) = with(state) else { return };
    let explorer = system::copies_for_explorer();
    let mut corner = POINT { x: (440.0 * scale) as i32, y: (32.0 * scale) as i32 };
    // SAFETY: the menu is ours, lives through the calls and is destroyed here.
    let chosen = unsafe {
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        _ = ClientToScreen(handle, &mut corner);
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |flags, id, text: &str| _ = AppendMenuW(menu, flags, id, &HSTRING::from(text));
        add(MF_STRING, MENU_FILES, words::choose_files());
        add(MF_STRING, MENU_FOLDER, words::choose_folder());
        add(MF_SEPARATOR, 0, "");
        let mark = if verify { MF_CHECKED } else { MF_UNCHECKED };
        add(MF_STRING | mark, MENU_VERIFY, words::verify_menu());
        // What is not verified has no list.
        let mark = match (verify, sums) {
            (true, true) => MF_CHECKED,
            (true, false) => MF_UNCHECKED,
            (false, _) => MF_GRAYED,
        };
        add(MF_STRING | mark, MENU_SUMS, words::sums_menu());
        let mark = if leaves { MF_CHECKED } else { MF_UNCHECKED };
        add(MF_STRING | mark, MENU_LEAVE, words::leave_menu());
        if let Some(yes) = explorer {
            let mark = if yes { MF_CHECKED } else { MF_UNCHECKED };
            add(MF_STRING | mark, MENU_EXPLORER, words::explorer_menu());
        }
        // Whoever owns the menu deletes it too.
        if let Ok(names) = CreatePopupMenu() {
            for (at, way) in Naming::ALL.into_iter().enumerate() {
                let example = way.names(words::example().as_ref()).next().unwrap_or_default();
                let mark = if way == naming { MF_CHECKED } else { MF_UNCHECKED };
                let example = HSTRING::from(example.as_os_str());
                _ = AppendMenuW(names, MF_STRING | mark, MENU_NAMING + at, &example);
            }
            add(MF_POPUP, names.0 as usize, words::keep_both_menu());
        }
        add(MF_SEPARATOR, 0, "");
        add(MF_STRING, MENU_CHECK, words::check_menu());
        add(MF_STRING, MENU_MAKE, words::make_menu());
        add(MF_SEPARATOR, 0, "");
        add(MF_STRING, MENU_LOOKS, words::looks());
        add(MF_SEPARATOR, 0, "");
        add(MF_STRING | MF_GRAYED, 0, &words::about());
        with(|window| window.in_menu = true);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD, corner.x, corner.y, None, handle, None);
        with(|window| window.in_menu = false);
        _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    match chosen {
        MENU_FILES => perform(handle, Effect::Choose { folder: false }),
        MENU_FOLDER => perform(handle, Effect::Choose { folder: true }),
        MENU_VERIFY => {
            system::save_verifies(!verify);
            with(|window| window.app.verify = !verify);
        }
        MENU_SUMS => {
            system::save_sums(!sums);
            with(|window| window.app.sums = !sums);
        }
        MENU_CHECK => {
            if let Some(list) = system::choose_list(handle) {
                with(|window| window.app.offer(list, true));
                update(handle, Vec::new());
            }
        }
        MENU_MAKE => {
            if let Some(folder) = system::choose_folder(handle, false) {
                audit(handle, Audit { folder, list: None });
            }
        }
        MENU_LEAVE => {
            system::save_leaves(!leaves);
            with(|window| window.app.leaves = !leaves);
            update(handle, Vec::new());
        }
        MENU_LOOKS => {
            with(|window| window.app.is_dressing ^= true);
            update(handle, Vec::new());
        }
        way if let Some(&naming) =
            way.checked_sub(MENU_NAMING).and_then(|at| Naming::ALL.get(at)) =>
        {
            system::save_naming(naming);
            with(|window| window.app.naming = naming);
            update(handle, Vec::new());
        }
        MENU_EXPLORER => system::save_copies_for_explorer(explorer == Some(false)),
        _ => {}
    }
}

fn point(lparam: LPARAM) -> (i32, i32) {
    (i32::from(lparam.0 as i16), i32::from((lparam.0 >> 16) as i16))
}

/// Everything that Windows tells the window. `None` leaves it to Windows.
fn hear(handle: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let nothing = Some(LRESULT(0));
    match message {
        // The whole window is ours: no title bar nor borders.
        WM_NCCALCSIZE if wparam.0 != 0 => nothing,
        WM_NCHITTEST => {
            let (x, y) = point(lparam);
            let mut at = POINT { x, y };
            // SAFETY: the window is ours.
            unsafe { _ = windows::Win32::Graphics::Gdi::ScreenToClient(handle, &mut at) };
            // It moves from anywhere that is not a button.
            let button = with(|window| window.button_at(at.x, at.y))?;
            Some(LRESULT(if button.is_some() { HTCLIENT } else { HTCAPTION } as isize))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: the window is ours, and every `BeginPaint` has its `EndPaint`.
            unsafe {
                let dc = BeginPaint(handle, &mut ps);
                with(|window| {
                    if let Some(s) = window.draw() {
                        let (w, h) = (s.width as i32, s.height as i32);
                        _ = BitBlt(dc, 0, 0, w, h, Some(s.dc), 0, 0, SRCCOPY);
                    }
                });
                _ = EndPaint(handle, &ps);
            }
            nothing
        }
        WM_TIMER => {
            let effects = with(Window::tick)?;
            update(handle, effects);
            match with(Window::visit).unwrap_or(Step::Stay) {
                Step::Stay => {}
                // SAFETY: the window is ours.
                Step::Show => unsafe {
                    _ = ShowWindow(handle, SW_SHOWNORMAL);
                    _ = SetForegroundWindow(handle);
                },
                Step::Leave => perform(handle, Effect::Exit),
            }
            nothing
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lparam);
            let follow = with(|window| {
                if let Some((copy, Button::Scroll)) = window.touch.pressed {
                    window.drag(copy, y, false);
                    window.look_again();
                }
                let over = window.button_at(x, y);
                if mem::replace(&mut window.touch.over, over) != over {
                    // It says what would happen before anybody presses.
                    window.look_again();
                }
                if window.mouse.1 != (x, y) {
                    window.mouse = (Instant::now(), (x, y));
                }
                !mem::replace(&mut window.followed, true)
            })?;
            if follow {
                let mut ask = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: handle,
                    dwHoverTime: 0,
                };
                // SAFETY: the structure says its size.
                unsafe { _ = TrackMouseEvent(&mut ask) };
            }
            repaint(handle)
        }
        WM_MOUSELEAVE => {
            with(|window| {
                (window.followed, window.touch.over) = (false, None);
                window.look_again();
            });
            repaint(handle)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(lparam);
            with(|window| {
                window.touch.pressed = window.button_at(x, y);
                window.touch.focus = None;
                match window.touch.pressed {
                    Some((copy, Button::Scroll)) => window.drag(copy, y, true),
                    // What is typed no longer goes where it went.
                    _ => window.app.stop_typing(),
                }
                window.look_again();
            });
            // SAFETY: the window is ours.
            unsafe { SetCapture(handle) };
            repaint(handle)
        }
        WM_LBUTTONUP => {
            // SAFETY: it only lets the mouse go.
            unsafe { _ = ReleaseCapture() };
            let (x, y) = point(lparam);
            let effects = with(|window| {
                let pressed = window.touch.pressed.take();
                match pressed.filter(|_| pressed == window.button_at(x, y)) {
                    Some(button) => {
                        // As they were when the mouse was let go: 8 is Ctrl, and 4 is Shift.
                        let (control, shift) = (wparam.0 & 8 != 0, wparam.0 & 4 != 0);
                        window.app.keys = Keys { control, shift };
                        window.app.press(button, Instant::now())
                    }
                    None => Vec::new(),
                }
            })?;
            update(handle, effects);
            nothing
        }
        // Anywhere that is not a button: it shows the files, or puts them away.
        WM_NCLBUTTONDBLCLK if wparam.0 == HTCAPTION as usize => {
            let effects = with(|window| {
                window.app.press((window.app.first(), Button::Detail), Instant::now())
            })?;
            update(handle, effects);
            nothing
        }
        // A drive came or went.
        WM_DEVICECHANGE => {
            with(|window| window.app.look_for_drives());
            update(handle, Vec::new());
            None
        }
        WM_RBUTTONUP | WM_NCRBUTTONUP => {
            menu(handle);
            nothing
        }
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(wparam.0 as u16);
            // SAFETY: it only asks about the keyboard.
            if key == VK_V && unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0 {
                paste(handle);
                return nothing;
            }
            let effects = with(|window| window.key(key))?;
            update(handle, effects);
            nothing
        }
        WM_CHAR => {
            with(|window| window.letter(wparam.0 as u16));
            update(handle, Vec::new());
            nothing
        }
        WM_MOUSEWHEEL => {
            with(|window| {
                window.wheel += i32::from((wparam.0 >> 16) as u16 as i16);
                // Three rows for each step of the wheel, and less for those that are finer.
                let rows = window.wheel / 40;
                window.wheel %= 40;
                if let Some(list) = window.app.list_below() {
                    list.scroll(-(rows as isize));
                }
            });
            update(handle, Vec::new());
            nothing
        }
        WM_PASTE => {
            paste(handle);
            nothing
        }
        WM_DROPFILES => {
            let drop = HDROP(wparam.0 as *mut c_void);
            let files = system::files_of(drop);
            // SAFETY: Windows gave it with this message, and nobody uses it again.
            unsafe {
                DragFinish(drop);
                _ = SetForegroundWindow(handle);
            }
            // With Shift, as in the Explorer. The dialog that follows says it clearly.
            // SAFETY: it only asks about a key.
            let shift = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) } < 0;
            let moves = shift || with(|window| window.app.moves) == Some(true);
            post(handle, Request { files, to: None, moves, visit: false });
            nothing
        }
        WM_COPYDATA => {
            // SAFETY: with this message Windows passes this structure, and it lives until we answer.
            let data = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref() }?;
            // On its way out it takes nothing: whoever sends it tries again, and opens another.
            let (kind, moves) = (data.dwData & !MOVES, data.dwData & MOVES != 0);
            let takes = with(|window| !window.gone && !window.app.is_closing()) == Some(true);
            if !takes || !matches!(kind, FILES | VISIT) || data.lpData.is_null() {
                return None;
            }
            // SAFETY: Windows copied that many bytes for us. They may not be aligned.
            let bytes = unsafe {
                std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize)
            };
            post(handle, Request { moves, ..unpack(&units(bytes), kind == VISIT) });
            Some(LRESULT(1))
        }
        INBOX => {
            // One at a time: each one may open a dialog.
            while let Some(Some(request)) = with(|window| window.inbox.pop()) {
                receive(handle, request);
            }
            nothing
        }
        WM_DPICHANGED => {
            // SAFETY: with this message Windows passes this structure.
            let to = unsafe { (lparam.0 as *const RECT).as_ref() }?;
            with(|window| {
                window.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                window.fonts = Fonts::new(window.scale);
            });
            // SAFETY: the window is ours.
            unsafe {
                let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE;
                _ = SetWindowPos(handle, None, to.left, to.top, 0, 0, flags);
            }
            update(handle, Vec::new());
            nothing
        }
        WM_SETTINGCHANGE => {
            with(|window| {
                window.dark = system::is_dark();
                window.calm = is_calm();
                let calm = window.calm;
                window.motions.iter_mut().for_each(|(_, motion)| motion.calm = calm);
            });
            dress(handle);
            repaint(handle)
        }
        WM_CLOSE => {
            let effects = with(|window| window.app.press((0, Button::Close), Instant::now()))?;
            update(handle, effects);
            nothing
        }
        WM_QUERYENDSESSION => {
            // Windows tells the person that a copy is going on, and lets them choose.
            let busy = with(|window| window.app.is_copying()).unwrap_or(false);
            Some(LRESULT(isize::from(!busy)))
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            // Windows gives five seconds.
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(4500)
                && with(|window| window.app.shut_down(Instant::now())) == Some(false)
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            nothing
        }
        WM_DESTROY => {
            // SAFETY: it only leaves a message.
            unsafe { PostQuitMessage(0) };
            nothing
        }
        _ => None,
    }
}

fn repaint(handle: HWND) -> Option<LRESULT> {
    // SAFETY: the window is ours.
    unsafe { _ = InvalidateRect(Some(handle), None, false) };
    Some(LRESULT(0))
}

/// Leaves it for later, so that whoever sent it does not have to wait for a dialog.
fn post(handle: HWND, request: Request) {
    with(|window| window.inbox.insert(0, request));
    // SAFETY: the window is ours.
    unsafe { _ = PostMessageW(Some(handle), INBOX, WPARAM(0), LPARAM(0)) };
}

unsafe extern "system" fn procedure(
    handle: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the same that Windows gave us.
    let usual = || unsafe { DefWindowProcW(handle, message, wparam, lparam) };
    hear(handle, message, wparam, lparam).unwrap_or_else(usual)
}

/// Shadow, round corners and the color of what Windows draws around.
fn dress(handle: HWND) {
    let Some(theme) = with(|window| window.theme()) else { return };
    let dark = BOOL::from(!std::ptr::eq(theme, &LIGHT));
    let (corners, no_edge) = (DWMWCP_ROUND, DWMWA_COLOR_NONE);
    let margins = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 0, cyBottomHeight: 1 };
    // SAFETY: each length is that of the value next to it. Windows 10 does not know about corners
    // nor about edges. Ours is always there, and one is enough.
    let is_round = unsafe {
        _ = DwmExtendFrameIntoClientArea(handle, &margins);
        _ = DwmSetWindowAttribute(
            handle,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            4,
        );
        let corners = (&raw const corners).cast();
        let no_edge = (&raw const no_edge).cast();
        _ = DwmSetWindowAttribute(handle, DWMWA_BORDER_COLOR, no_edge, 4);
        DwmSetWindowAttribute(handle, DWMWA_WINDOW_CORNER_PREFERENCE, corners, 4).is_ok()
    };
    with(|window| window.is_round = is_round);
}

fn is_calm() -> bool {
    let mut animates = BOOL(1);
    let to: *mut c_void = (&raw mut animates).cast();
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    // SAFETY: `to` has room for the answer.
    unsafe { _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(to), none) };
    !animates.as_bool()
}

/// `fiuw [files…] [--to folder] [--move]`, or `fiuw [--move] --list file` from the Explorer. `None`
/// if there was a list and it could not be read.
fn from_arguments() -> Option<Request> {
    let mut request = Request { files: Vec::new(), to: None, moves: false, visit: false };
    let mut arguments = std::env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == "--to" {
            request.to = arguments.next().and_then(|folder| std::path::absolute(folder).ok());
        } else if argument == "--move" {
            request.moves = true;
        } else if argument == "--list" {
            let list = read_list(Path::new(&arguments.next()?))?;
            return Some(Request { moves: request.moves, ..list });
        } else {
            request.files.extend(std::path::absolute(argument).ok());
        }
    }
    Some(request)
}

/// What the library of the Explorer wrote. Nobody else needs it, so it is deleted.
fn read_list(list: &Path) -> Option<Request> {
    let bytes = std::fs::read(list).ok()?;
    let request = unpack(&units(&bytes), true);
    let is_ours = |name: &str| name.starts_with("request-") && name.ends_with(".txt");
    if list.file_name().and_then(|name| name.to_str()).is_some_and(is_ours) {
        let _ = std::fs::remove_file(list);
    }
    (request.to.is_some() && !request.files.is_empty()).then_some(request)
}

fn units(bytes: &[u8]) -> Vec<u16> {
    bytes.as_chunks::<2>().0.iter().map(|&pair| u16::from_le_bytes(pair)).collect()
}

/// To send it to the window that is already open: the destination, or nothing, and the files.
fn pack(request: &Request) -> Vec<u16> {
    let to = request.to.iter().flat_map(|path| path.as_os_str().encode_wide());
    let mut text: Vec<u16> = to.collect();
    for file in &request.files {
        text.push(0);
        text.extend(file.as_os_str().encode_wide());
    }
    text
}

fn unpack(text: &[u16], visit: bool) -> Request {
    let mut parts = text.split(|&c| c == 0).map(|part| PathBuf::from(OsString::from_wide(part)));
    let to = parts.next().filter(|to| !to.as_os_str().is_empty());
    Request { files: parts.collect(), to, moves: false, visit }
}

/// Gives it to the window that is open, if it is there and takes it.
fn hand_over(request: &Request) -> bool {
    // SAFETY: the texts and the data live through the calls.
    unsafe {
        let Ok(other) = FindWindowW(CLASS, None) else { return false };
        let mut process = 0;
        GetWindowThreadProcessId(other, Some(&mut process));
        _ = AllowSetForegroundWindow(process);
        let text = pack(request);
        let data = COPYDATASTRUCT {
            dwData: if request.visit { VISIT } else { FILES }
                | if request.moves { MOVES } else { 0 },
            cbData: (text.len() * 2) as u32,
            lpData: text.as_ptr().cast_mut().cast(),
        };
        // Whoever pastes in the Explorer did not ask for the window that they put away.
        if !request.visit && IsIconic(other).as_bool() {
            _ = ShowWindow(other, SW_RESTORE);
        }
        if IsWindowVisible(other).as_bool() && !IsIconic(other).as_bool() {
            _ = SetForegroundWindow(other);
        }
        let mut answer = 0;
        let sent = SendMessageTimeoutW(
            other,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM((&raw const data) as isize),
            SMTO_ABORTIFHUNG,
            10_000,
            Some(&mut answer),
        );
        sent.0 != 0 && answer == 1
    }
}

/// Everything goes to the same window: two copies at once to the same drive only get in the way.
/// It gives what makes this one the only one, if it has to open it.
fn be_first(request: &Request) -> windows::core::Result<Option<Owned<HANDLE>>> {
    // The other may be just starting, or about to leave.
    for _ in 0..200 {
        // SAFETY: the name lives through the call, and nobody else has that handle.
        let (only_one, is_new) = unsafe {
            let only_one = CreateMutexW(None, false, w!("Local\\Fiu"))?;
            (Owned::new(only_one), GetLastError() != ERROR_ALREADY_EXISTS)
        };
        if is_new {
            return Ok(Some(only_one));
        }
        drop(only_one);
        if hand_over(request) {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(Some(Owned::default()))
}

pub fn run() -> windows::core::Result<()> {
    words::speak_spanish(system::is_spanish());
    let Some(request) = from_arguments() else {
        alert(words::lost_list());
        return Ok(());
    };
    // It is let go at the end by hand: with a disk that does not answer, Windows may keep what is
    // left of this program for a while, and it must not get in the way of the next one.
    let Some(_only_one) = be_first(&request)? else { return Ok(()) };
    // SAFETY: the usual way to create a window. Everything passed lives through each call.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // The icon of the program.
        let icon = |size| {
            let icon = PCWSTR(std::ptr::without_provenance(1));
            let side = GetSystemMetrics(size);
            LoadImageW(Some(instance), icon, IMAGE_ICON, side, side, LR_SHARED)
                .map(|handle| HICON(handle.0))
                .unwrap_or_default()
        };
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: icon(SM_CXICON),
            hIconSm: icon(SM_CXSMICON),
            lpszClassName: CLASS,
            ..Default::default()
        });
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let handle = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            w!("Fiu"),
            style,
            CW_USEDEFAULT,
            0,
            10,
            10,
            None,
            None,
            Some(instance),
            None,
        )?;
        let scale = GetDpiForWindow(handle) as f32 / 96.0;
        let mut app = App::new(Store::of_this_person(), system::verifies(), system::looks());
        app.sums = system::sums();
        app.leaves = system::leaves();
        app.naming = system::naming();
        let fonts = Fonts::new(scale);
        let first = view(&app, &|text, font| fonts.measure(text, font, scale));
        WINDOW.with(|window| {
            *window.borrow_mut() = Some(Window {
                handle,
                app,
                view: first,
                motions: Vec::new(),
                calm: is_calm(),
                touch: Touch::default(),
                followed: false,
                mouse: (Instant::now(), (0, 0)),
                dark: system::is_dark(),
                is_round: false,
                scale,
                fonts,
                surface: None,
                taskbar: system::Taskbar::new(),
                last_tick: Instant::now(),
                pace: None,
                blocking_shutdown: false,
                inbox: Vec::new(),
                visit: request.visit.then(|| Visit::new(Instant::now())),
                goodbye: Goodbye::default(),
                in_menu: false,
                wheel: 0,
                half: None,
                gone: false,
            });
        });
        dress(handle);
        center(handle, scale);
        update(handle, Vec::new());
        DragAcceptFiles(handle, true);
        if !request.visit {
            _ = ShowWindow(handle, SW_SHOWNORMAL);
        }
        if !request.files.is_empty() {
            post(handle, request);
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// In the middle of the screen that it was given, with room for it to grow.
fn center(handle: HWND, scale: f32) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the window is ours, and the structure says its size.
    unsafe {
        let monitor = MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(monitor, &mut screen).as_bool() {
            let work = screen.rcWork;
            let x = (work.left + work.right - (WIDTH * scale) as i32) / 2;
            let y = (work.top + work.bottom - (260.0 * scale) as i32) / 2;
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE;
            _ = SetWindowPos(handle, None, x, y, 0, 0, flags);
        }
    }
}

/// Without a window there is nowhere else to say it.
pub fn complain(error: &windows::core::Error) {
    alert(&format!("{}\n{}", words::no_window(), error.message()));
}

fn alert(text: &str) {
    // SAFETY: the texts live through the call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Fiu"), MB_OK | MB_ICONERROR) };
}
