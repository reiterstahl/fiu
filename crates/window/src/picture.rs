//! The little pictures of two files with the same name. Whoever makes them is another process of
//! this program: opening a picture or a video runs code of other programs, which may break or never
//! come back, and it must not take a copy down with it.

use crate::canvas::Picture;
use fiu_core::cloud;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT,
};
use windows::core::HSTRING;

/// Enough for a screen at 250 %.
const SIDE: usize = 144;
const ORDER: &str = "--picture";
const ONLY_ICON: &str = "--icon";
/// After this nobody is looking at it any more.
const LET_GO: Duration = Duration::from_millis(500);

/// It arrives later, or never.
pub type Later = Arc<OnceLock<Picture>>;

/// Somebody is making a picture. When it goes away, the file is let go.
pub struct Maker(Child);

/// Asks for the picture of a file. Those that are only in the cloud are not brought for this.
pub fn of(path: &Path, metadata: &std::fs::Metadata) -> (Later, Option<Maker>) {
    let later = Later::default();
    // The program of the tests is not this one.
    if cfg!(test) {
        return (later, None);
    }
    let maker = ask(path, cloud::is_away(metadata), later.clone());
    (later, maker)
}

fn ask(path: &Path, only_icon: bool, later: Later) -> Option<Maker> {
    let mut order = Command::new(std::env::current_exe().ok()?);
    order.arg(ORDER).args(only_icon.then_some(ONLY_ICON)).arg(path);
    order.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut maker = order.creation_flags(CREATE_NO_WINDOW.0).spawn().ok()?;
    let from = maker.stdout.take()?;
    let listener = thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        let most = (SIDE * SIDE * 4 + 8) as u64;
        if from.take(most).read_to_end(&mut bytes).is_ok()
            && let Some(picture) = unpack(&bytes)
        {
            let _ = later.set(picture);
        }
    });
    let maker = Maker(maker);
    listener.ok().map(|_| maker)
}

impl Drop for Maker {
    /// The file has to be free before anybody replaces it.
    fn drop(&mut self) {
        let _ = self.0.kill();
        let start = Instant::now();
        while matches!(self.0.try_wait(), Ok(None)) && start.elapsed() < LET_GO {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

fn unpack(bytes: &[u8]) -> Option<Picture> {
    let mut numbers = bytes.as_chunks::<4>().0.iter().map(|&four| u32::from_le_bytes(four));
    let (width, height) = (numbers.next()? as usize, numbers.next()? as usize);
    let pixels: Vec<u32> = numbers.collect();
    let is_right = (1..=SIDE).contains(&width)
        && (1..=SIDE).contains(&height)
        && pixels.len() == width * height;
    is_right.then_some(Picture { pixels, width, height })
}

/// If that is what this process is for, it makes the picture and returns `true`.
pub fn serve() -> bool {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().is_none_or(|order| order != ORDER) {
        return false;
    }
    let mut rest: Vec<OsString> = arguments.collect();
    let path = rest.pop().unwrap_or_default();
    let how = if rest.is_empty() { SIIGBF_RESIZETOFIT } else { SIIGBF_ICONONLY };
    if let Some(picture) = make(Path::new(&path), how) {
        let sizes = [picture.width as u32, picture.height as u32];
        let bytes: Vec<u8> =
            sizes.into_iter().chain(picture.pixels).flat_map(u32::to_le_bytes).collect();
        let _ = std::io::stdout().write_all(&bytes);
    }
    true
}

fn make(path: &Path, how: SIIGBF) -> Option<Picture> {
    let size = SIZE { cx: SIDE as i32, cy: SIDE as i32 };
    // SAFETY: the text lives through the calls, and the image is ours.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let file: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let image = file.GetImage(size, how).ok()?;
        let picture = pixels(image);
        _ = DeleteObject(image.into());
        picture
    }
}

fn pixels(image: HBITMAP) -> Option<Picture> {
    let mut about = BITMAP::default();
    let length = size_of::<BITMAP>() as i32;
    // SAFETY: `about` has room for what `length` announces, and `pixels` for what `info` does.
    unsafe {
        if GetObjectW(image.into(), length, Some((&raw mut about).cast())) == 0 {
            return None;
        }
        let (width, height) = (about.bmWidth, about.bmHeight.abs());
        let mut pixels = vec![0_u32; usize::try_from(width.checked_mul(height)?).ok()?];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: from top to bottom.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let to = Some(pixels.as_mut_ptr().cast());
        let lines = GetDIBits(dc, image, 0, height as u32, to, &mut info, DIB_RGB_COLORS);
        _ = DeleteDC(dc);
        if lines != height {
            return None;
        }
        // Without that information, it is solid.
        if pixels.iter().all(|pixel| pixel >> 24 == 0) {
            pixels.iter_mut().for_each(|pixel| *pixel |= 0xFF00_0000);
        }
        Some(Picture { pixels, width: width as usize, height: height as usize })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_travels_whole_or_not_at_all() {
        let bytes: Vec<u8> = [2_u32, 1, 7, 9].into_iter().flat_map(u32::to_le_bytes).collect();
        assert_eq!(unpack(&bytes).unwrap().pixels, [7, 9]);
        assert!(unpack(&bytes[..12]).is_none(), "it was cut");
        assert!(unpack(&[]).is_none());
        let huge: Vec<u8> = [60_000_u32, 60_000].into_iter().flat_map(u32::to_le_bytes).collect();
        assert!(unpack(&huge).is_none());
    }

    #[test]
    fn windows_makes_one_of_any_file() {
        let picture = make(&std::env::current_exe().unwrap(), SIIGBF_RESIZETOFIT).unwrap();
        assert!(picture.width.max(picture.height) <= SIDE, "{}", picture.width);
        assert!(picture.pixels.iter().any(|pixel| pixel >> 24 != 0));
        assert!(make(Path::new(r"C:\there is nothing here"), SIIGBF_RESIZETOFIT).is_none());
    }
}
