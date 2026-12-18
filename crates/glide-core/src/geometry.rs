/// Screen point in global display points, origin top-left of the main display.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn center(&self) -> Point {
        Point { x: self.x + self.w / 2.0, y: self.y + self.h / 2.0 }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }

    /// A rect of `size` centred on `p`, for marking a bare point.
    pub fn around(p: Point, size: f64) -> Self {
        Self::new(p.x - size / 2.0, p.y - size / 2.0, size, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_and_intersection() {
        let r = Rect::new(10.0, 10.0, 20.0, 10.0);
        assert_eq!(r.center(), Point { x: 20.0, y: 15.0 });
        assert!(r.intersects(&Rect::new(25.0, 15.0, 10.0, 10.0)));
        assert!(!r.intersects(&Rect::new(30.0, 10.0, 5.0, 5.0)));
        assert!(Rect::new(0.0, 0.0, 0.0, 5.0).is_empty());
    }
}
