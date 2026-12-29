//! How fast the copy goes, now and since it began.

use std::time::{Duration, Instant};

/// Enough for a point every few pixels on any screen.
const MOST_POINTS: usize = 1200;
/// Shorter than this, one big block arriving looks like a jump.
const EVERY: Duration = Duration::from_millis(120);

/// Reading back takes this long without copying anything before it is called checking. Between small
/// files, or with a slow drive, it would come and go too fast to be read.
const ONLY_CHECKING: f64 = 0.6;

/// How far the copy is at one moment, in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reached {
    /// Handed to the drive.
    pub copied: u64,
    /// Read back and compared.
    pub compared: u64,
    /// Of all there is to do, copying and checking together.
    pub work: u64,
    /// Where in the whole copy it is, counting what did not have to be copied.
    pub place: u64,
}

/// What the drive is busy with, and how many bytes per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speed {
    Copying(f64),
    Checking(f64),
}

/// Remembers the speed at every point of the copy.
pub struct Pace {
    /// How many bytes had been copied, and how fast it was going.
    points: Vec<(u64, f32)>,
    last: Option<(Instant, Reached)>,
    /// Bytes copied per second, without the small jumps. It stays as it was while it only checks.
    copying: f64,
    checking: f64,
    /// Seconds since it last copied something, as long as it is checking.
    only_checking: f64,
    /// Of all the work, and slower to change, to guess how much is left. With how much it has seen,
    /// from 0 to 1.
    steady: (f64, f64),
    measured: f64,
}

impl Pace {
    pub fn new() -> Self {
        Self {
            points: Vec::new(),
            last: None,
            copying: 0.0,
            checking: 0.0,
            only_checking: 0.0,
            steady: (0.0, 0.0),
            measured: 0.0,
        }
    }

    pub fn look(&mut self, at: Instant, now: Reached) {
        let Some((before, last)) = self.last else {
            self.last = Some((at, now));
            return;
        };
        let time = at.duration_since(before);
        if time < EVERY {
            return;
        }
        self.last = Some((at, now));
        let seconds = time.as_secs_f64();
        // A file that fails gives back its bytes.
        let speed = |now: u64, last: u64| now.saturating_sub(last) as f64 / seconds;
        let (copied, compared) =
            (speed(now.copied, last.copied), speed(now.compared, last.compared));
        let part = |over: f64| 1.0 - (-seconds / over).exp();
        let follow = |old: f64, new: f64| {
            if old == 0.0 { new } else { old + (new - old) * part(0.6) }
        };
        if copied == 0.0 && compared > 0.0 {
            self.only_checking += seconds;
        } else {
            self.copying = follow(self.copying, copied);
            // While it reads back nothing either, it goes on being what it was.
            if copied > 0.0 {
                self.only_checking = 0.0;
            }
        }
        self.checking = follow(self.checking, compared);
        // It begins knowing nothing, so that the first moments do not weigh more than the rest.
        let part = part(6.0);
        let (sum, seen) = self.steady;
        let work = speed(now.work, last.work);
        self.steady = (sum + (work - sum) * part, seen + (1.0 - seen) * part);
        self.measured += seconds;
        match self.points.last_mut() {
            // While it only checks, the place does not change.
            Some(last) if last.0 >= now.place => last.1 = last.1.max(self.copying as f32),
            _ => self.points.push((now.place, self.copying as f32)),
        }
        if self.points.len() > MOST_POINTS {
            // Pairs become one, and the curve stays the same.
            self.points = self
                .points
                .chunks(2)
                .map(|pair| {
                    let last = pair[pair.len() - 1];
                    (last.0, pair.iter().map(|p| p.1).sum::<f32>() / pair.len() as f32)
                })
                .collect();
        }
    }

    /// After a pause, the time that went by does not count.
    pub fn rest(&mut self) {
        self.last = None;
    }

    pub fn speed(&self) -> Speed {
        if self.only_checking >= ONLY_CHECKING {
            Speed::Checking(self.checking)
        } else {
            Speed::Copying(self.copying)
        }
    }

    /// `None` while there is not enough to guess.
    pub fn seconds_for(&self, work: u64) -> Option<f64> {
        let (sum, seen) = self.steady;
        (self.measured >= 1.5 && sum > 1.0).then_some(work as f64 / (sum / seen))
    }

    pub fn has_curve(&self) -> bool {
        !self.points.is_empty()
    }

    /// The height, from 0 to 1, at each of `width` columns that stand for `total` bytes.
    pub fn curve(&self, total: u64, width: usize) -> Vec<f32> {
        let top = self.points.iter().map(|p| p.1).fold(1.0, f32::max) * 1.05;
        let mut points = self.points.iter().peekable();
        let mut before = (0_u64, self.points.first().map_or(0.0, |p| p.1 * 0.3));
        (0..width)
            .map(|x| {
                let place = (x as f64 + 0.5) / width as f64 * total as f64;
                while let Some(point) = points.next_if(|p| (p.0 as f64) < place) {
                    before = *point;
                }
                let speed = match points.peek() {
                    Some(next) => {
                        let part = (place - before.0 as f64) / (next.0 - before.0).max(1) as f64;
                        before.1 + (next.1 - before.1) * part.clamp(0.0, 1.0) as f32
                    }
                    None => before.1,
                };
                speed / top
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only_copied(done: u64) -> Reached {
        Reached { copied: done, compared: 0, work: done, place: done }
    }

    #[track_caller]
    fn assert_copying(pace: &Pace, expected: f64) {
        let speed = pace.speed();
        assert!(matches!(speed, Speed::Copying(it) if (it - expected).abs() < 1.0), "{speed:?}");
    }

    fn copied(speeds: &[u64]) -> Pace {
        let (mut pace, start, mut done) = (Pace::new(), Instant::now(), 0);
        pace.look(start, Reached::default());
        for (i, speed) in speeds.iter().enumerate() {
            done += speed;
            pace.look(start + Duration::from_secs(i as u64 + 1), only_copied(done));
        }
        pace
    }

    #[test]
    fn it_settles_on_the_real_speed_and_guesses_what_is_left() {
        let pace = copied(&[1000; 60]);
        assert_copying(&pace, 1000.0);
        assert!((pace.seconds_for(5000).unwrap() - 5.0).abs() < 0.1);
        assert_eq!(Pace::new().seconds_for(5), None);
    }

    #[test]
    fn the_curve_follows_the_speed_and_never_leaves_the_box() {
        let speeds: Vec<u64> = (0..5000).map(|i| if i < 2500 { 1000 } else { 100 }).collect();
        let pace = copied(&speeds);
        assert!(pace.points.len() <= MOST_POINTS);
        let total = speeds.iter().sum();
        let curve = pace.curve(total, 560);
        assert!(curve.iter().all(|h| (0.0..=1.0).contains(h)));
        assert!(curve[250] > 0.9 && curve[550] < 0.2, "{} {}", curve[250], curve[550]);
        assert_eq!(Pace::new().curve(0, 4).len(), 4);
    }

    #[test]
    fn a_pause_does_not_look_like_going_slowly() {
        let (mut pace, start) = (Pace::new(), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        pace.look(at(0), only_copied(0));
        pace.look(at(1), only_copied(1000));
        pace.rest();
        pace.look(at(1000), only_copied(1000));
        pace.look(at(1001), only_copied(2000));
        assert_copying(&pace, 1000.0);
    }
    /// Two big files, one after the other: each is copied, and then read back twice as fast.
    #[test]
    fn copying_and_checking_have_each_their_own_speed() {
        let (mut pace, start, mut now) = (Pace::new(), Instant::now(), Reached::default());
        pace.look(start, now);
        let mut tenth = 0;
        for _ in 0..2 {
            for (copied, compared, times) in [(100, 0, 40), (0, 200, 20)] {
                for _ in 0..times {
                    tenth += 2;
                    now.copied += copied;
                    now.compared += compared;
                    now.work = (now.copied + now.compared) / 2;
                    now.place = now.copied;
                    pace.look(start + Duration::from_millis(tenth * 100), now);
                }
                if copied > 0 {
                    assert_copying(&pace, 500.0);
                } else {
                    let speed = pace.speed();
                    assert!(matches!(speed, Speed::Checking(it) if it > 950.0), "{speed:?}");
                }
            }
        }
        // Checking the first one leaves no hole in the curve.
        assert!(pace.curve(8000, 100)[2..].iter().all(|height| *height > 0.9));
    }
}
