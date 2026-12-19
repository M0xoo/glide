//! 2048 in a browser tab: arrow keys slide the tiles; a new tile lands after each move that
//! changed the board. Seeded, so a run can be played again the same way.

use crate::app::{chord, App, Widget};
use crate::files::Files;
use glide_core::Rect;

pub struct Game {
    board: [[u32; 4]; 4],
    score: u32,
    seed: u64,
    pub moves: u32,
}

const BOARD: Rect = Rect::new(450.0, 260.0, 400.0, 400.0);

impl Game {
    pub fn new(seed: u64) -> Self {
        let mut g = Self { board: [[0; 4]; 4], score: 0, seed: seed.max(1), moves: 0 };
        g.spawn();
        g.spawn();
        g
    }

    fn rand(&mut self) -> u64 {
        // xorshift64
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }

    fn spawn(&mut self) {
        let empty: Vec<(usize, usize)> = (0..16).map(|i| (i / 4, i % 4)).filter(|&(r, c)| self.board[r][c] == 0).collect();
        if empty.is_empty() {
            return;
        }
        let (r, c) = empty[(self.rand() % empty.len() as u64) as usize];
        self.board[r][c] = if self.rand().is_multiple_of(10) { 4 } else { 2 };
    }

    /// Slide one row towards index 0, merging pairs once. Returns the points scored.
    fn slide(row: [u32; 4]) -> ([u32; 4], u32) {
        let tiles: Vec<u32> = row.into_iter().filter(|&v| v > 0).collect();
        let (mut out, mut points, mut i) = (vec![], 0, 0);
        while i < tiles.len() {
            if i + 1 < tiles.len() && tiles[i] == tiles[i + 1] {
                out.push(tiles[i] * 2);
                points += tiles[i] * 2;
                i += 2;
            } else {
                out.push(tiles[i]);
                i += 1;
            }
        }
        out.resize(4, 0);
        ([out[0], out[1], out[2], out[3]], points)
    }

    /// Move the tiles; whether anything moved.
    pub fn play(&mut self, dir: &str) -> bool {
        let before = self.board;
        for k in 0..4 {
            let cells: [(usize, usize); 4] = match dir {
                "left" => [(k, 0), (k, 1), (k, 2), (k, 3)],
                "right" => [(k, 3), (k, 2), (k, 1), (k, 0)],
                "up" => [(0, k), (1, k), (2, k), (3, k)],
                _ => [(3, k), (2, k), (1, k), (0, k)],
            };
            let (row, points) = Self::slide(cells.map(|(r, c)| self.board[r][c]));
            for (i, (r, c)) in cells.into_iter().enumerate() {
                self.board[r][c] = row[i];
            }
            self.score += points;
        }
        let moved = self.board != before;
        if moved {
            self.moves += 1;
            self.spawn();
        }
        moved
    }

    pub fn over(&self) -> bool {
        (0..4).all(|r| (0..4).all(|c| {
            let v = self.board[r][c];
            v != 0 && (c == 3 || self.board[r][c + 1] != v) && (r == 3 || self.board[r + 1][c] != v)
        }))
    }

    pub fn best(&self) -> u32 {
        self.board.iter().flatten().copied().max().unwrap_or(0)
    }
}

impl App for Game {
    fn name(&self) -> &str {
        "Google Chrome"
    }
    fn title(&self) -> String {
        "2048".into()
    }
    fn frame(&self) -> Rect {
        super::WINDOW
    }
    fn widgets(&self) -> Vec<Widget> {
        let w = super::WINDOW;
        let mut out = vec![
            Widget::new("TextField", "Address and search bar", Rect::new(w.x + 80.0, w.y + 40.0, w.w - 100.0, 26.0)).value("localhost:8048/2048.html"),
            Widget::new("Heading", "2048", Rect::new(BOARD.x, BOARD.y - 60.0, 120.0, 40.0)),
            Widget::new("StaticText", format!("Score {}", self.score), Rect::new(BOARD.x + 260.0, BOARD.y - 50.0, 140.0, 24.0)),
        ];
        if self.over() {
            out.push(Widget::new("StaticText", "Game over!", Rect::new(BOARD.x + 120.0, BOARD.y + 180.0, 160.0, 30.0)));
        }
        for (r, row) in self.board.iter().enumerate() {
            for (c, &v) in row.iter().enumerate() {
                let cell = Rect::new(BOARD.x + c as f64 * 100.0 + 5.0, BOARD.y + r as f64 * 100.0 + 5.0, 90.0, 90.0);
                out.push(Widget::new("Cell", if v == 0 { String::new() } else { v.to_string() }, cell));
            }
        }
        out
    }
    fn press(&mut self, _: usize, _: &mut Files) -> Result<(), String> {
        Ok(())
    }
    fn key(&mut self, combo: &str, _: &mut Files) -> bool {
        let k = chord(combo);
        if matches!(k.as_str(), "left" | "right" | "up" | "down") {
            self.play(&k);
            return true;
        }
        false
    }
    fn type_text(&mut self, _: &str, _: &mut Files) {}
    fn state(&self) -> String {
        format!("score {} best {} moves {}{}", self.score, self.best(), self.moves, if self.over() { " over" } else { "" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_merge_once_per_move() {
        assert_eq!(Game::slide([2, 2, 2, 2]), ([4, 4, 0, 0], 8));
        assert_eq!(Game::slide([0, 4, 0, 4]), ([8, 0, 0, 0], 8));
        assert_eq!(Game::slide([2, 4, 8, 16]), ([2, 4, 8, 16], 0));
    }

    #[test]
    fn a_seeded_game_plays_to_its_end() {
        let mut g = Game::new(7);
        let mut n = 0;
        while !g.over() && n < 5_000 {
            for d in ["down", "left", "right", "up"] {
                if g.play(d) {
                    break;
                }
            }
            n += 1;
        }
        assert!(g.over(), "never ended");
        assert!(g.best() >= 64);
    }
}
