//! A four-function calculator, with buttons named as macOS Calculator's are and the same keys.

use crate::app::{chord, App, Widget};
use crate::files::Files;
use glide_core::Rect;

pub struct Calculator {
    display: String,
    acc: Option<f64>,
    op: Option<char>,
    fresh: bool,
}

impl Default for Calculator {
    fn default() -> Self {
        Self { display: "0".into(), acc: None, op: None, fresh: true }
    }
}

const BUTTONS: [(&str, char); 18] = [
    ("All Clear", 'c'), ("Divide", '/'), ("Multiply", '*'), ("Subtract", '-'), ("Add", '+'), ("Equals", '='),
    ("0", '0'), ("1", '1'), ("2", '2'), ("3", '3'), ("4", '4'), ("5", '5'), ("6", '6'), ("7", '7'), ("8", '8'), ("9", '9'),
    ("Decimal", '.'), ("Delete", '<'),
];

const FRAME: Rect = Rect::new(500.0, 200.0, 240.0, 380.0);

impl Calculator {
    fn input(&mut self, c: char) {
        match c {
            '0'..='9' | '.' => {
                if self.fresh {
                    self.display.clear();
                    self.fresh = false;
                }
                if c != '.' || !self.display.contains('.') {
                    self.display.push(c);
                }
            }
            '<' => {
                self.display.pop();
                if self.display.is_empty() {
                    self.display = "0".into();
                    self.fresh = true;
                }
            }
            'c' => *self = Self::default(),
            '+' | '-' | '*' | '/' | '=' => {
                let x: f64 = self.display.parse().unwrap_or(0.0);
                let result = match (self.acc, self.op) {
                    (Some(a), Some('+')) => a + x,
                    (Some(a), Some('-')) => a - x,
                    (Some(a), Some('*')) => a * x,
                    (Some(a), Some('/')) => a / x,
                    _ => x,
                };
                self.display = show(result);
                self.acc = Some(result);
                self.op = (c != '=').then_some(c);
                self.fresh = true;
            }
            _ => {}
        }
    }
}

fn show(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{}", (x * 1e10).round() / 1e10)
    }
}

impl App for Calculator {
    fn name(&self) -> &str {
        "Calculator"
    }
    fn title(&self) -> String {
        "Calculator".into()
    }
    fn frame(&self) -> Rect {
        FRAME
    }
    fn widgets(&self) -> Vec<Widget> {
        let mut out = vec![Widget::new("StaticText", "", Rect::new(FRAME.x + 10.0, FRAME.y + 40.0, FRAME.w - 20.0, 50.0)).value(self.display.clone())];
        for (i, (label, _)) in BUTTONS.iter().enumerate() {
            let (col, row) = (i % 4, i / 4);
            out.push(Widget::new("Button", *label, Rect::new(FRAME.x + 10.0 + col as f64 * 56.0, FRAME.y + 100.0 + row as f64 * 52.0, 50.0, 46.0)));
        }
        out
    }
    fn press(&mut self, index: usize, _: &mut Files) -> Result<(), String> {
        let (_, c) = BUTTONS.get(index.checked_sub(1).ok_or("not a button")?).ok_or("no such button")?;
        self.input(*c);
        Ok(())
    }
    fn key(&mut self, combo: &str, _: &mut Files) -> bool {
        let c = match chord(combo).as_str() {
            "return" | "=" => '=',
            "escape" | "c" => 'c',
            "delete" => '<',
            "shift+=" | "+" => '+',
            "shift+8" | "*" => '*',
            k if k.len() == 1 => k.chars().next().unwrap_or(' '),
            _ => return false,
        };
        self.input(c);
        true
    }
    fn type_text(&mut self, text: &str, _: &mut Files) {
        for c in text.chars() {
            self.input(match c {
                '×' | 'x' => '*',
                '÷' => '/',
                '\n' => '=',
                c => c,
            });
        }
    }
    fn state(&self) -> String {
        self.display.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works_a_sum_typed_or_pressed() {
        let (mut c, mut f) = (Calculator::default(), Files::new());
        c.type_text("1234*56=", &mut f);
        assert_eq!(c.state(), "69104");
        let add = c.widgets().iter().position(|w| w.label == "Add").unwrap();
        c.press(add, &mut f).unwrap();
        c.type_text("6\n", &mut f);
        assert_eq!(c.state(), "69110");
    }
}
