//! Lists of SHA-256 sums, as `sha256sum` writes them. Linux, macOS and other copiers read them too.
//!
//! A list may come from anybody, so a path in it is only accepted if it stays inside the folder that
//! it describes. Otherwise, checking a list would be enough to make this computer knock on another
//! one and introduce itself.

use std::fmt::Write;
use std::path::{Component, Path, PathBuf};

/// The SHA-256 of a file.
pub type Sum = [u8; 32];

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    /// From the folder that the list is about.
    pub path: PathBuf,
    pub sum: Sum,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct List {
    pub entries: Vec<Entry>,
    /// The lines that could not be understood, or that lead somewhere else. The first one is 1.
    pub strange: Vec<usize>,
}

impl List {
    /// Skips blank lines and comments, and takes either kind of slash and of line ending.
    pub fn read(content: &[u8]) -> Self {
        // This is how an old PowerShell saves text.
        let text = content.strip_prefix(b"\xFF\xFE").map(|wide| {
            let units = wide.as_chunks().0.iter().map(|&pair| u16::from_le_bytes(pair));
            char::decode_utf16(units)
                .map(|letter| letter.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect::<String>()
        });
        let content = match &text {
            Some(text) => text.as_bytes(),
            None => content.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(content),
        };
        let mut list = Self::default();
        for (number, line) in content.split(|&byte| byte == b'\n').enumerate() {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.trim_ascii().is_empty() || line.starts_with(b"#") || line.starts_with(b";") {
                continue;
            }
            match str::from_utf8(line).ok().and_then(entry) {
                Some(entry) => list.entries.push(entry),
                None => list.strange.push(number + 1),
            }
        }
        list
    }

    /// What everything in it is inside of: a folder, or the file itself if there is only one. Empty if
    /// it is all over the place.
    pub fn inside(&self) -> PathBuf {
        common(self.entries.iter().map(|entry| &*entry.path))
    }
}

/// The longest path that all of them begin with.
pub fn common<'a>(mut paths: impl Iterator<Item = &'a Path>) -> PathBuf {
    let mut common = paths.next().unwrap_or(Path::new("")).to_owned();
    for path in paths {
        while !path.starts_with(&common) {
            common.pop();
        }
    }
    common
}

/// `<64 digits> *<path>`. Without the asterisk there are two spaces.
fn entry(line: &str) -> Option<Entry> {
    let (digits, rest) = line.split_at_checked(64)?;
    let name = rest.strip_prefix([' ', '\t'])?;
    let name = name.strip_prefix([' ', '*']).unwrap_or(name);
    let mut sum = [0; 32];
    for (byte, pair) in sum.iter_mut().zip(digits.as_bytes().as_chunks::<2>().0) {
        let digit = |digit: u8| char::from(digit).to_digit(16);
        *byte = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
    }
    Some(Entry { path: inside(name)?, sum })
}

/// A path that stays inside its folder, whatever it is joined to.
fn inside(name: &str) -> Option<PathBuf> {
    // The colon is for drives, and for the other streams of a file.
    let is_odd = |letter: char| letter.is_control() || r#"<>:"|?*"#.contains(letter);
    if name.starts_with(['/', '\\']) || name.contains(is_odd) {
        return None;
    }
    let parts = || name.split(['/', '\\']).filter(|part| !matches!(*part, "" | "."));
    (parts().next().is_some() && parts().all(|part| part != "..")).then(|| parts().collect())
}

/// The line of a file. `None` if its name cannot be written in a list.
pub fn line(path: &Path, sum: &Sum) -> Option<String> {
    let mut line = String::new();
    for byte in sum {
        let _ = write!(line, "{byte:02x}");
    }
    let mut before = " *";
    for part in path.components() {
        let Component::Normal(part) = part else { return None };
        let part = part.to_str().filter(|part| !part.contains(char::is_control))?;
        line.extend([before, part]);
        before = "/";
    }
    line.push('\n');
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGITS: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn read(text: &str) -> List {
        List::read(text.as_bytes())
    }

    fn paths(list: &List) -> Vec<&str> {
        list.entries.iter().map(|entry| entry.path.to_str().unwrap()).collect()
    }

    #[test]
    fn what_is_written_is_read_back() {
        let sum = read(&format!("{DIGITS} *a")).entries[0].sum;
        assert_eq!((sum[0], sum[31]), (0xba, 0xad));
        let path: PathBuf = ["two words", " ñandú 日本 100%.txt"].iter().collect();
        let line = line(&path, &sum).unwrap();
        assert_eq!(line, format!("{DIGITS} *two words/ ñandú 日本 100%.txt\n"));
        assert_eq!(read(&line), List { entries: vec![Entry { path, sum }], strange: vec![] });
    }

    #[test]
    fn a_list_knows_what_it_is_about() {
        let inside = |paths: &[&str]| {
            let text: String = paths.iter().map(|path| format!("{DIGITS} *{path}\n")).collect();
            read(&text)
                .inside()
                .iter()
                .map(|it| it.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(inside(&["Videos/a", "Videos/b/c"]), ["Videos"]);
        assert_eq!(inside(&["Videos/b/a", "Videos/b/c", "Videos/b/d/e"]), ["Videos", "b"]);
        assert_eq!(inside(&["Videos/a"]), ["Videos", "a"]);
        assert!(inside(&["Videos/a", "Videos 2/a"]).is_empty() && inside(&[]).is_empty());
    }

    #[test]
    fn lists_of_other_programs_are_understood() {
        let upper = DIGITS.to_uppercase();
        let text = format!(
            "\u{FEFF}; by another program\r\n\r\n{DIGITS}  ./a b/c.txt\r\n{upper} *d\\e.txt\r\n\
             {DIGITS} f.txt\n# the end"
        );
        let expected: Vec<String> = [&["a b", "c.txt"][..], &["d", "e.txt"], &["f.txt"]]
            .map(|parts| parts.iter().collect::<PathBuf>().to_str().unwrap().to_owned())
            .into();
        let list = read(&text);
        assert_eq!(
            (paths(&list), &list.strange[..]),
            (expected.iter().map(|s| &**s).collect(), &[][..])
        );

        let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(List::read(&wide), list);
    }

    #[test]
    fn no_path_leads_out_of_the_folder() {
        for path in [
            "/etc/passwd",
            r"\\server\share\x",
            r"\\?\C:\x",
            "//server/share/x",
            r"C:\x",
            "C:x",
            "../x",
            r"a\..\..\x",
            "a/..",
            "x:stream",
            ".",
            "",
            "a\u{7}b",
            "a?",
        ] {
            let list = read(&format!("{DIGITS} *{path}\n"));
            assert_eq!((list.entries.len(), &list.strange[..]), (0, &[1][..]), "{path}");
        }
    }

    #[test]
    fn what_is_not_a_line_is_counted_and_the_rest_is_read() {
        let short = &DIGITS[1..];
        let text = format!("hello\n{short} *a\n{DIGITS} *b\n{DIGITS}\nñ{DIGITS} *c\n");
        let list = read(&text);
        assert_eq!((paths(&list), &list.strange[..]), (vec!["b"], &[1, 2, 4, 5][..]));
        let broken = [DIGITS.as_bytes(), b" *\xFF.txt"].concat();
        assert_eq!(List::read(&broken).strange, [1]);
    }

    #[test]
    fn a_name_with_a_line_break_is_not_written() {
        assert_eq!(line(Path::new("a\nb"), &[0; 32]), None);
        assert_eq!(line(Path::new("../a"), &[0; 32]), None);
    }
}
