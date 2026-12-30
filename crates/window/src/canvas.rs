//! Draws shapes with soft edges on a plain array of pixels. It is all the window needs, so there is
//! no graphics library to load before showing it.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub u32);

impl Color {
    fn channels(self) -> [f32; 3] {
        [self.0 >> 16 & 0xFF, self.0 >> 8 & 0xFF, self.0 & 0xFF].map(|c| c as f32)
    }

    /// Part of the way to another color.
    pub fn towards(self, other: Self, part: f32) -> Self {
        let (a, b) = (self.channels(), other.channels());
        let mix = |i: usize| (a[i] + (b[i] - a[i]) * part.clamp(0.0, 1.0)).round() as u32;
        Self(mix(0) << 16 | mix(1) << 8 | mix(2))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn scaled(&self, by: f32) -> Self {
        Self { x: self.x * by, y: self.y * by, w: self.w * by, h: self.h * by }
    }

    pub fn grown(&self, by: f32) -> Self {
        Self { x: self.x - by, y: self.y - by, w: self.w + 2.0 * by, h: self.h + 2.0 * by }
    }
}

/// Closed shapes made of straight lines.
#[derive(Clone, Debug, Default)]
pub struct Shape(Vec<Vec<(f32, f32)>>);

impl Shape {
    /// Reads the drawing of an SVG path: `M`, `L`, `H`, `V`, `C` and `Z`, always absolute.
    pub fn svg(path: &str) -> Self {
        let mut shapes = Vec::new();
        let mut current: Vec<(f32, f32)> = Vec::new();
        let mut rest = path;
        while let Some(start) = rest.find(|c: char| c.is_ascii_alphabetic()) {
            let command = rest.as_bytes()[start];
            rest = &rest[start + 1..];
            let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len());
            let numbers: Vec<f32> = rest[..end]
                .split([' ', ','])
                .filter(|text| !text.is_empty())
                .filter_map(|text| text.parse().ok())
                .collect();
            rest = &rest[end..];
            let last = current.last().copied().unwrap_or_default();
            match command {
                b'M' => {
                    shapes.push(std::mem::take(&mut current));
                    current.extend(numbers.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])));
                }
                b'L' => current.extend(numbers.as_chunks::<2>().0.iter().map(|p| (p[0], p[1]))),
                b'H' => current.extend(numbers.iter().map(|&x| (x, last.1))),
                b'V' => current.extend(numbers.iter().map(|&y| (last.0, y))),
                b'C' => {
                    let mut from = last;
                    for c in numbers.as_chunks::<6>().0 {
                        for step in 1..=8 {
                            let t = step as f32 / 8.0;
                            let u = 1.0 - t;
                            let mix = |a: f32, b: f32, c: f32, d: f32| {
                                u * u * u * a
                                    + 3.0 * u * u * t * b
                                    + 3.0 * u * t * t * c
                                    + t * t * t * d
                            };
                            current.push((
                                mix(from.0, c[0], c[2], c[4]),
                                mix(from.1, c[1], c[3], c[5]),
                            ));
                        }
                        from = (c[4], c[5]);
                    }
                }
                _ => {}
            }
        }
        shapes.push(current);
        shapes.retain(|shape| shape.len() > 2);
        Self(shapes)
    }

    /// The points around a rectangle with round corners.
    pub fn outline(r: Rect, radius: f32) -> Vec<(f32, f32)> {
        let radius = radius.min(r.w / 2.0).min(r.h / 2.0);
        let corners = [
            (r.x + r.w - radius, r.y + radius, -90.0_f32),
            (r.x + r.w - radius, r.y + r.h - radius, 0.0),
            (r.x + radius, r.y + r.h - radius, 90.0),
            (r.x + radius, r.y + radius, 180.0),
        ];
        let mut points = Vec::with_capacity(37);
        for (x, y, from) in corners {
            for step in 0..=8 {
                let angle = (from + step as f32 * 11.25).to_radians();
                points.push((x + radius * angle.cos(), y + radius * angle.sin()));
            }
        }
        points
    }

    /// Only the edge of a rectangle with round corners, towards the inside.
    pub fn ring(r: Rect, thick: f32, radius: f32) -> Self {
        let inner = Rect::new(r.x + thick, r.y + thick, r.w - 2.0 * thick, r.h - 2.0 * thick);
        let mut hole = Self::outline(inner, (radius - thick).max(0.0));
        hole.reverse();
        Self(vec![Self::outline(r, radius), hole])
    }

    /// A line of some width along those points.
    pub fn line(points: &[(f32, f32)], width: f32) -> Self {
        let half = width / 2.0;
        let mut shapes = Vec::new();
        for pair in points.windows(2) {
            let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
            let length = (bx - ax).hypot(by - ay).max(0.001);
            let (dx, dy) = ((bx - ax) / length * half, (by - ay) / length * half);
            shapes.push(vec![
                (ax - dx - dy, ay - dy + dx),
                (bx + dx - dy, by + dy + dx),
                (bx + dx + dy, by + dy - dx),
                (ax - dx + dy, ay - dy - dx),
            ]);
        }
        Self(shapes)
    }

    /// Bigger or smaller first, and then in its place.
    pub fn placed(mut self, scale: f32, x: f32, y: f32) -> Self {
        for point in self.0.iter_mut().flatten() {
            *point = (point.0 * scale + x, point.1 * scale + y);
        }
        self
    }
}

/// An image, from top to bottom. The first byte of each pixel says how solid it is, and the colors
/// are already as weak as it asks, which is how Windows gives them.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub pixels: Vec<u32>,
    pub width: usize,
    pub height: usize,
}

/// Pixels as Windows wants them, from top to bottom.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

impl Canvas<'_> {
    pub fn clear(&mut self, color: Color) {
        self.pixels.fill(color.0);
    }

    pub fn blend(&mut self, x: usize, y: usize, color: Color, alpha: f32) {
        if x < self.width && y < self.height && alpha > 0.0 {
            let pixel = &mut self.pixels[y * self.width + x];
            *pixel = Color(*pixel).towards(color, alpha).0;
        }
    }

    pub fn rect(&mut self, r: Rect, color: Color, alpha: f32) {
        self.shape(
            &Shape(vec![vec![
                (r.x, r.y),
                (r.x + r.w, r.y),
                (r.x + r.w, r.y + r.h),
                (r.x, r.y + r.h),
            ]]),
            color,
            alpha,
        );
    }

    /// As big as it fits in there, and in the middle. Each pixel is the average of those it covers.
    pub fn picture(&mut self, picture: &Picture, r: Rect, alpha: f32) {
        let (w, h) = (picture.width as f32, picture.height as f32);
        let fit = (r.w / w).min(r.h / h);
        let (wide, high) = ((w * fit).round().max(1.0), (h * fit).round().max(1.0));
        let left = (r.x + (r.w - wide) / 2.0).round().max(0.0) as usize;
        let top = (r.y + (r.h - high) / 2.0).round().max(0.0) as usize;
        let covered = |at: usize, new: f32, old: usize| {
            let from = (at as f32 / new * old as f32) as usize;
            let until = ((at + 1) as f32 / new * old as f32).ceil() as usize;
            from.min(old - 1)..until.clamp(from.min(old - 1) + 1, old)
        };
        for y in 0..(high as usize).min(self.height.saturating_sub(top)) {
            let rows = covered(y, high, picture.height);
            for x in 0..(wide as usize).min(self.width.saturating_sub(left)) {
                let columns = covered(x, wide, picture.width);
                let many = (rows.len() * columns.len()) as f32;
                let mut sum = [0.0_f32; 4];
                for row in rows.clone() {
                    for &pixel in &picture.pixels[row * picture.width..][columns.clone()] {
                        for (part, byte) in sum.iter_mut().zip(pixel.to_be_bytes()) {
                            *part += f32::from(byte);
                        }
                    }
                }
                let [solid, new @ ..] = sum.map(|part| part / many * alpha);
                let pixel = &mut self.pixels[(top + y) * self.width + left + x];
                let old = Color(*pixel).channels();
                let mix =
                    |i: usize| (new[i] + old[i] * (1.0 - solid / 255.0)).round().min(255.0) as u32;
                *pixel = mix(0) << 16 | mix(1) << 8 | mix(2);
            }
        }
    }

    /// Each row of pixels is cut in four, and along each cut the exact part of every pixel counts.
    pub fn shape(&mut self, shape: &Shape, color: Color, alpha: f32) {
        const CUTS: usize = 4;
        let points = || shape.0.iter().flatten();
        let top = points().map(|p| p.1).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
        let bottom = points().map(|p| p.1).fold(f32::MIN, f32::max).ceil().max(0.0) as usize;
        let mut cover = vec![0.0_f32; self.width];
        let mut crossings: Vec<(f32, i32)> = Vec::new();
        for y in top..bottom.min(self.height) {
            cover.fill(0.0);
            for cut in 0..CUTS {
                let at = y as f32 + (cut as f32 + 0.5) / CUTS as f32;
                crossings.clear();
                for closed in &shape.0 {
                    for (i, &a) in closed.iter().enumerate() {
                        let b = closed[(i + 1) % closed.len()];
                        if (a.1 <= at) != (b.1 <= at) {
                            let x = a.0 + (at - a.1) / (b.1 - a.1) * (b.0 - a.0);
                            crossings.push((x, if a.1 < b.1 { 1 } else { -1 }));
                        }
                    }
                }
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut winding = 0;
                for (i, &(x, turn)) in crossings.iter().enumerate() {
                    winding += turn;
                    if winding != 0
                        && let Some(&(until, _)) = crossings.get(i + 1)
                    {
                        span(&mut cover, x, until, 1.0 / CUTS as f32);
                    }
                }
            }
            for (x, &part) in cover.iter().enumerate() {
                self.blend(x, y, color, part.min(1.0) * alpha);
            }
        }
    }
}

fn span(cover: &mut [f32], from: f32, until: f32, weight: f32) {
    let (from, until) = (from.max(0.0), until.min(cover.len() as f32));
    if until <= from {
        return;
    }
    let (first, last) = (from as usize, (until.ceil() as usize).min(cover.len()));
    for (x, part) in cover.iter_mut().enumerate().take(last).skip(first) {
        *part += ((x as f32 + 1.0).min(until) - (x as f32).max(from)) * weight;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(draw: impl Fn(&mut Canvas)) -> Vec<u32> {
        let mut pixels = vec![0; 100];
        draw(&mut Canvas { pixels: &mut pixels, width: 10, height: 10 });
        pixels
    }

    #[test]
    fn edges_are_exact_and_nothing_leaks_out() {
        let white = Color(0xFF_FFFF);
        let pixels = drawn(|c| c.rect(Rect::new(1.0, 1.0, 2.5, 2.0), white, 1.0));
        assert_eq!(
            [pixels[11], pixels[12], pixels[13], pixels[14]],
            [0xFF_FFFF, 0xFF_FFFF, 0x80_8080, 0]
        );
        assert_eq!((pixels[1], pixels[31]), (0, 0));
        // Half outside, and it does not matter.
        let pixels = drawn(|c| c.rect(Rect::new(-5.0, -5.0, 100.0, 7.0), white, 1.0));
        assert!(
            pixels[..20].iter().all(|&p| p == 0xFF_FFFF) && pixels[20..].iter().all(|&p| p == 0)
        );
    }

    #[test]
    fn a_picture_fits_in_the_middle_and_keeps_its_proportions() {
        // Twice as wide as high: white, and half of nothing.
        let mut pixels = vec![0xFFFF_FFFF; 16 * 8];
        pixels[16 * 4..].fill(0);
        let picture = Picture { pixels, width: 16, height: 8 };
        let drawn = drawn(|c| c.picture(&picture, Rect::new(1.0, 1.0, 8.0, 8.0), 1.0));
        let white = drawn.iter().enumerate().filter(|&(_, &p)| p == 0xFF_FFFF);
        let places: Vec<_> = white.map(|(at, _)| (at % 10, at / 10)).collect();
        assert_eq!((places.len(), places[0], places[15]), (16, (1, 3), (8, 4)));
        assert_eq!(drawn.iter().filter(|&&p| p != 0).count(), 16);
        // Bigger than it is, faded, and half outside.
        let dot = Picture { pixels: vec![0xFFFF_FFFF], width: 1, height: 1 };
        let drawn = self::drawn(|c| c.picture(&dot, Rect::new(6.0, 6.0, 8.0, 8.0), 0.5));
        assert_eq!((drawn[66], drawn[99], drawn[55]), (0x80_8080, 0x80_8080, 0));
    }

    #[test]
    fn svg_paths_and_lines_are_filled() {
        let white = Color(0xFF_FFFF);
        let square = Shape::svg("M2 2H8V8H2Z");
        let pixels = drawn(|c| c.shape(&square, white, 1.0));
        assert_eq!(pixels.iter().filter(|&&p| p == 0xFF_FFFF).count(), 36);
        let half = drawn(|c| c.shape(&square.clone().placed(0.5, 0.0, 0.0), white, 1.0));
        assert_eq!(half.iter().filter(|&&p| p == 0xFF_FFFF).count(), 9);
        let line = drawn(|c| c.shape(&Shape::line(&[(2.0, 5.0), (8.0, 5.0)], 2.0), white, 1.0));
        assert_eq!((line[45], line[55], line[35], line[65]), (0xFF_FFFF, 0xFF_FFFF, 0, 0));
    }
}
