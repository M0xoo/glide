//! Screenshots of the simulated screen, drawn in memory: boxes for controls, a 5×7 bitmap font
//! for their text, encoded as JPEG like a real capture.

use crate::app::Widget;
use glide_core::Rect;

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    px: Vec<[u8; 3]>,
}

pub const WHITE: [u8; 3] = [255, 255, 255];
pub const BLACK: [u8; 3] = [20, 20, 20];
const GREY: [u8; 3] = [200, 200, 200];
const LIGHT: [u8; 3] = [238, 238, 238];
const BLUE: [u8; 3] = [40, 110, 230];
const DESK: [u8; 3] = [90, 120, 160];

impl Canvas {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![DESK; w * h] }
    }

    pub fn fill(&mut self, r: Rect, c: [u8; 3]) {
        let (x0, y0) = (r.x.max(0.0) as usize, r.y.max(0.0) as usize);
        let (x1, y1) = (((r.x + r.w) as usize).min(self.w), ((r.y + r.h) as usize).min(self.h));
        for y in y0..y1 {
            for x in x0..x1 {
                self.px[y * self.w + x] = c;
            }
        }
    }

    pub fn outline(&mut self, r: Rect, c: [u8; 3], t: f64) {
        self.fill(Rect::new(r.x, r.y, r.w, t), c);
        self.fill(Rect::new(r.x, r.y + r.h - t, r.w, t), c);
        self.fill(Rect::new(r.x, r.y, t, r.h), c);
        self.fill(Rect::new(r.x + r.w - t, r.y, t, r.h), c);
    }

    /// Text from (x, y), its lines wrapped to `width`, glyphs `scale` pixels per dot.
    pub fn text(&mut self, x: f64, y: f64, width: f64, s: &str, c: [u8; 3], scale: usize) {
        let advance = 6 * scale;
        let per_line = ((width / advance as f64) as usize).max(1);
        let mut row = 0;
        for line in s.split('\n') {
            let chars: Vec<char> = line.chars().collect();
            for chunk in chars.chunks(per_line).chain(chars.is_empty().then_some(&[][..])) {
                for (i, ch) in chunk.iter().enumerate() {
                    self.glyph(x as usize + i * advance, y as usize + row * 9 * scale, *ch, c, scale);
                }
                row += 1;
            }
        }
    }

    fn glyph(&mut self, x: usize, y: usize, ch: char, c: [u8; 3], scale: usize) {
        let rows = glyph(ch);
        for (dy, bits) in rows.iter().enumerate() {
            for dx in 0..5 {
                if bits & (0x10 >> dx) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let (px, py) = (x + dx * scale + sx, y + dy * scale + sy);
                            if px < self.w && py < self.h {
                                self.px[py * self.w + px] = c;
                            }
                        }
                    }
                }
            }
        }
    }

    /// The part `r` of the canvas (cut to it), as a canvas of its own.
    pub fn crop(&self, r: Rect) -> Canvas {
        let (x0, y0) = ((r.x.max(0.0) as usize).min(self.w - 1), (r.y.max(0.0) as usize).min(self.h - 1));
        let (x1, y1) = ((((r.x + r.w) as usize).min(self.w)).max(x0 + 1), (((r.y + r.h) as usize).min(self.h)).max(y0 + 1));
        let mut px = Vec::with_capacity((x1 - x0) * (y1 - y0));
        for y in y0..y1 {
            px.extend_from_slice(&self.px[y * self.w + x0..y * self.w + x1]);
        }
        Canvas { w: x1 - x0, h: y1 - y0, px }
    }

    /// The canvas at most `max_width` wide (nearest pixel), as JPEG. Returns it with its size.
    pub fn jpeg(&self, max_width: u32) -> (Vec<u8>, u32, u32) {
        let w = (max_width as usize).clamp(1, self.w);
        let h = (self.h * w / self.w).max(1);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                rgb.extend_from_slice(&self.px[(y * self.h / h) * self.w + x * self.w / w]);
            }
        }
        let mut out = vec![];
        let encoder = jpeg_encoder::Encoder::new(&mut out, 80);
        let _ = encoder.encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb);
        (out, w as u32, h as u32)
    }
}

/// Draw a window and its widgets.
pub fn window(c: &mut Canvas, frame: Rect, title: &str, widgets: &[Widget]) {
    c.fill(frame, WHITE);
    c.fill(Rect::new(frame.x, frame.y, frame.w, 28.0), LIGHT);
    c.outline(frame, GREY, 1.0);
    c.text(frame.x + frame.w / 2.0 - title.len() as f64 * 6.0, frame.y + 7.0, frame.w, title, BLACK, 2);
    for w in widgets {
        let r = w.frame;
        let shown = match (&w.value, w.label.is_empty()) {
            (Some(v), true) => v.clone(),
            (Some(v), false) if w.role != "Row" => format!("{} {v}", w.label),
            _ => w.label.clone(),
        };
        match w.role {
            "Button" => {
                c.fill(r, LIGHT);
                c.outline(r, GREY, 1.0);
                c.text(r.x + 4.0, r.y + r.h / 2.0 - 7.0, r.w - 8.0, &shown, BLACK, 2);
            }
            "TextArea" | "TextField" => {
                c.outline(r, if w.focused { BLUE } else { GREY }, 2.0);
                c.text(r.x + 6.0, r.y + 6.0, r.w - 12.0, w.value.as_deref().unwrap_or(""), BLACK, 2);
            }
            "Cell" => {
                let v: u32 = w.label.parse().unwrap_or(0);
                let shade = 230u8.saturating_sub((v.max(1).ilog2() * 14) as u8);
                c.fill(r, if v == 0 { GREY } else { [250, shade, 120] });
                c.text(r.x + 10.0, r.y + r.h / 2.0 - 10.0, r.w - 20.0, &w.label, BLACK, 3);
            }
            "Row" => {
                if w.focused {
                    c.fill(r, BLUE);
                }
                c.text(r.x + 6.0, r.y + 4.0, r.w - 12.0, &shown, if w.focused { WHITE } else { BLACK }, 2);
            }
            _ => c.text(r.x, r.y, r.w, &shown, BLACK, if w.role == "Heading" { 4 } else { 2 }),
        }
    }
}

/// 5×7 dots for a character (upper case for letters); a box for anything else.
fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        ' ' => [0; 7],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' | '×' | '*' => [0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x00],
        'Y' => [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '.' => [0, 0, 0, 0, 0, 0x0C, 0x0C],
        ',' => [0, 0, 0, 0, 0x0C, 0x04, 0x08],
        ':' => [0, 0x0C, 0x0C, 0, 0x0C, 0x0C, 0],
        '-' | '−' => [0, 0, 0, 0x1F, 0, 0, 0],
        '+' => [0, 0x04, 0x04, 0x1F, 0x04, 0x04, 0],
        '=' => [0, 0, 0x1F, 0, 0x1F, 0, 0],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '÷' => [0, 0x04, 0, 0x1F, 0, 0x04, 0],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0, 0x04],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '_' => [0, 0, 0, 0, 0, 0, 0x1F],
        '~' => [0, 0, 0x08, 0x15, 0x02, 0, 0],
        '\'' | '’' => [0x04, 0x04, 0, 0, 0, 0, 0],
        '"' => [0x0A, 0x0A, 0, 0, 0, 0, 0],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '…' => [0, 0, 0, 0, 0, 0, 0x15],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_encodes_as_jpeg_at_the_width_asked() {
        let mut c = Canvas::new(1440, 900);
        c.text(10.0, 10.0, 400.0, "Score 128", BLACK, 2);
        let (jpeg, w, h) = c.jpeg(720);
        assert_eq!((w, h), (720, 450));
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "a JPEG");
    }
}
