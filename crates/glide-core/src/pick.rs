//! What the user points Glide at: an area they dragged over, or a spot (a click while picking,
//! or the pointer when they say "this" or "here"). It rides along with their next message as a
//! note, the ids of the elements in it, and a picture of it.

use crate::geometry::{Point, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Area(Rect),
    Point(Point),
}

/// A drag shorter than this (points) either way is a click: a spot, not an area.
pub const CLICK_SLOP: f64 = 6.0;
/// Around a spot, the picture covers this much (points): enough to see what it's part of.
const SPOT_W: f64 = 480.0;
const SPOT_H: f64 = 300.0;
/// Room left around an area in its picture, so its edges aren't cut.
const AREA_PAD: f64 = 8.0;

impl Pick {
    /// From a drag from `a` to `b`, either way round.
    pub fn from_drag(a: Point, b: Point) -> Self {
        let (w, h) = ((b.x - a.x).abs(), (b.y - a.y).abs());
        if w < CLICK_SLOP && h < CLICK_SLOP {
            return Pick::Point(a);
        }
        Pick::Area(Rect::new(a.x.min(b.x), a.y.min(b.y), w, h))
    }

    /// What the stage rings: the area, or a small circle on the spot.
    pub fn ring(&self) -> Rect {
        match *self {
            Pick::Area(r) => r,
            Pick::Point(p) => Rect::around(p, 22.0),
        }
    }

    /// The part of `screen` (the display it's on) to send a picture of.
    pub fn crop(&self, screen: Rect) -> Rect {
        let r = match *self {
            Pick::Area(r) => Rect::new(r.x - AREA_PAD, r.y - AREA_PAD, r.w + 2.0 * AREA_PAD, r.h + 2.0 * AREA_PAD),
            Pick::Point(p) => Rect::new(p.x - SPOT_W / 2.0, p.y - SPOT_H / 2.0, SPOT_W, SPOT_H),
        };
        clamp(r, screen)
    }

    /// Does `frame` (an element's) belong to the pick? In an area: its middle is inside. On a
    /// spot: it contains the spot (the caller keeps the smallest).
    pub fn holds(&self, frame: &Rect) -> bool {
        match *self {
            Pick::Area(r) => contains(&r, frame.center()),
            Pick::Point(p) => contains(frame, p),
        }
    }

    /// The short label the panel shows for it.
    pub fn label(&self) -> &'static str {
        match self {
            Pick::Area(_) => "Area",
            Pick::Point(_) => "Spot",
        }
    }

    /// What the agent is told. `by_pointer`: Glide took the spot from where the pointer was
    /// when the user said "this"; the user didn't pick it, so it's only a hint.
    pub fn note(&self, by_pointer: bool, crop: Option<Rect>) -> String {
        let pic = match crop {
            Some(c) => format!(" The image attached shows {} (screen {}).", if by_pointer { "what's around the pointer" } else { "it" }, at(&c)),
            None => String::new(),
        };
        match (*self, by_pointer) {
            (Pick::Area(r), _) => format!("[Picked] The user selected an area of the screen, {}. “This”, “here”, “these” mean what's in it.{pic}", at(&r)),
            (Pick::Point(p), false) => format!("[Picked] The user pointed at the spot @{:.0},{:.0}. “This”, “here” mean what's there.{pic}", p.x, p.y),
            (Pick::Point(p), true) => format!("[Pointer] The user's pointer is @{:.0},{:.0}. If it isn't clear from their words what “this” or “here” is, they likely mean what's under it.{pic}", p.x, p.y),
        }
    }
}

/// The user said something that points without naming it: "what's this?", "translate that",
/// "click here", "these two". Not "this week" or "that's it", nor "that" joining a clause ("tell
/// her that I'm late").
pub fn points_at(text: &str) -> bool {
    let words: Vec<String> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase().replace('’', "'"))
        .collect();
    let next = |i: usize| words.get(i + 1).map(String::as_str);
    words.iter().enumerate().any(|(i, w)| match w.as_str() {
        "here" => true,
        "these" | "those" => next(i) != Some("days"),
        "this" => !next(i).is_some_and(|n| TIME.contains(&n) || n == "is"),
        "that" => match next(i) {
            None => true,
            Some(n) => THINGS.contains(&n),
        },
        "what's" | "whats" => matches!(next(i), Some("this" | "that")),
        _ => false,
    })
}

/// "this week": a time, not a thing on screen.
const TIME: &[&str] = &[
    "week", "weekend", "month", "year", "morning", "afternoon", "evening", "time", "quarter", "semester", "monday", "tuesday",
    "wednesday", "thursday", "friday", "saturday", "sunday", "spring", "summer", "fall", "autumn", "winter",
];
/// "that one", "that button": a thing on screen.
const THINGS: &[&str] = &[
    "one", "ones", "thing", "button", "icon", "word", "words", "part", "bit", "error", "image", "picture", "photo", "link", "text", "line",
    "number", "chart", "graph", "box", "field", "menu", "window", "tab", "file", "folder", "message", "email", "item", "row", "cell",
    "table", "code", "sentence", "paragraph", "logo", "page", "area", "section",
];

fn at(r: &Rect) -> String {
    format!("@{:.0},{:.0} {:.0}×{:.0}", r.x, r.y, r.w, r.h)
}

fn contains(r: &Rect, p: Point) -> bool {
    p.x >= r.x && p.x <= r.x + r.w && p.y >= r.y && p.y <= r.y + r.h
}

/// `r` moved and cut to lie within `screen`.
fn clamp(r: Rect, screen: Rect) -> Rect {
    let w = r.w.min(screen.w);
    let h = r.h.min(screen.h);
    let x = r.x.clamp(screen.x, screen.x + screen.w - w);
    let y = r.y.clamp(screen.y, screen.y + screen.h - h);
    Rect::new(x, y, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1440.0, 900.0);

    #[test]
    fn a_drag_is_an_area_whichever_way_it_went() {
        let up_left = Pick::from_drag(Point { x: 300.0, y: 200.0 }, Point { x: 100.0, y: 50.0 });
        assert_eq!(up_left, Pick::Area(Rect::new(100.0, 50.0, 200.0, 150.0)));
    }

    #[test]
    fn a_click_is_a_spot() {
        assert_eq!(Pick::from_drag(Point { x: 10.0, y: 10.0 }, Point { x: 13.0, y: 12.0 }), Pick::Point(Point { x: 10.0, y: 10.0 }));
    }

    #[test]
    fn a_thin_drag_is_still_an_area() {
        // Underlining a line of text: wide but flat.
        assert!(matches!(Pick::from_drag(Point { x: 10.0, y: 10.0 }, Point { x: 400.0, y: 12.0 }), Pick::Area(_)));
    }

    #[test]
    fn the_picture_stays_on_the_screen() {
        let corner = Pick::Point(Point { x: 5.0, y: 890.0 }).crop(SCREEN);
        assert_eq!((corner.x, corner.y + corner.h), (0.0, 900.0));
        assert_eq!((corner.w, corner.h), (SPOT_W, SPOT_H));
        let second_display = Rect::new(1440.0, -200.0, 1920.0, 1080.0);
        let c = Pick::Point(Point { x: 1450.0, y: -190.0 }).crop(second_display);
        assert_eq!((c.x, c.y), (1440.0, -200.0));
    }

    #[test]
    fn an_area_bigger_than_the_screen_is_cut_to_it() {
        let c = Pick::Area(Rect::new(-50.0, -50.0, 3000.0, 2000.0)).crop(SCREEN);
        assert_eq!(c, SCREEN);
    }

    #[test]
    fn elements_belong_by_their_middle_or_by_holding_the_spot() {
        let area = Pick::Area(Rect::new(100.0, 100.0, 200.0, 100.0));
        assert!(area.holds(&Rect::new(150.0, 120.0, 40.0, 20.0)));
        assert!(area.holds(&Rect::new(90.0, 140.0, 40.0, 20.0)), "mostly inside");
        assert!(!area.holds(&Rect::new(0.0, 0.0, 1440.0, 900.0)), "the window around it isn't in it");
        let spot = Pick::Point(Point { x: 160.0, y: 130.0 });
        assert!(spot.holds(&Rect::new(150.0, 120.0, 40.0, 20.0)));
        assert!(!spot.holds(&Rect::new(300.0, 120.0, 40.0, 20.0)));
    }

    #[test]
    fn words_that_point() {
        for s in [
            "what's this?",
            "What is this",
            "translate that",
            "click here",
            "what does this button do",
            "compare these two",
            "Explain that error",
            "what’s that",
            "make this bigger",
            "is that one cheaper",
        ] {
            assert!(points_at(s), "{s}");
        }
    }

    #[test]
    fn words_that_dont() {
        for s in [
            "open Safari",
            "what's on my calendar this week",
            "tell her that I'm late",
            "remind me this afternoon",
            "this is taking long",
            "make sure that it works",
            "go to the next page",
            "thistle",
            "remind me this Friday",
            "book a table for this Saturday",
            "plan a trip this summer",
            "prices are high these days",
        ] {
            assert!(!points_at(s), "{s}");
        }
    }

    #[test]
    fn a_pointer_guess_is_worded_as_a_hint() {
        let p = Pick::Point(Point { x: 10.0, y: 20.0 });
        assert!(p.note(true, None).contains("likely"));
        assert!(p.note(false, None).starts_with("[Picked]"));
        let a = Pick::Area(Rect::new(1.0, 2.0, 3.0, 4.0)).note(false, Some(Rect::new(0.0, 0.0, 19.0, 20.0)));
        assert!(a.contains("@1,2 3×4") && a.contains("image attached"), "{a}");
    }
}
