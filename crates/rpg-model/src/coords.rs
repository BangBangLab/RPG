//! Strongly-typed coordinate systems and page transforms.
//!
//! Mixing PDF user space (bottom-left Y-up) with rotated display space
//! (top-left Y-down) is a common source of PDF bugs; distinct newtypes enforce
//! explicit conversion through [`PageTransform`].

use serde::{Deserialize, Serialize};

/// A point in unrotated PDF user space (bottom-left origin, Y pointing up, 1/72 in).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PdfPoint {
    /// Horizontal coordinate in PDF points.
    pub x: f32,
    /// Vertical coordinate in PDF points.
    pub y: f32,
}

impl PdfPoint {
    /// Construct a new [`PdfPoint`].
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned rectangle in PDF user space (bottom-left origin, Y pointing up).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PdfRect {
    /// Left X coordinate.
    pub x0: f32,
    /// Bottom Y coordinate.
    pub y0: f32,
    /// Right X coordinate.
    pub x1: f32,
    /// Top Y coordinate.
    pub y1: f32,
}

impl PdfRect {
    /// Construct a normalized [`PdfRect`] ensuring `x0 <= x1` and `y0 <= y1`.
    #[must_use]
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    /// Width in PDF points.
    #[must_use]
    pub fn width(self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    /// Height in PDF points.
    #[must_use]
    pub fn height(self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    /// Intersect two rectangles, clamping to an empty rectangle if disjoint.
    #[must_use]
    pub fn intersect(self, other: Self) -> Self {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1).max(x0);
        let y1 = self.y1.min(other.y1).max(y0);
        Self { x0, y0, x1, y1 }
    }

    /// Whether two rectangles overlap (or touch on an edge).
    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        self.x0 <= other.x1 && self.x1 >= other.x0 && self.y0 <= other.y1 && self.y1 >= other.y0
    }
}

/// A point in normalized display page space (top-left origin, Y pointing down,
/// after applying CropBox and `/Rotate`, measured in points).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PagePoint {
    /// Horizontal offset from the left edge of the cropped, rotated page.
    pub x: f32,
    /// Vertical offset from the top edge of the cropped, rotated page.
    pub y: f32,
}

impl PagePoint {
    /// Construct a new [`PagePoint`].
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned rectangle in display page space (top-left origin, Y pointing down).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PageRect {
    /// Left X coordinate in points.
    pub x0: f32,
    /// Top Y coordinate in points.
    pub y0: f32,
    /// Right X coordinate in points.
    pub x1: f32,
    /// Bottom Y coordinate in points.
    pub y1: f32,
}

impl PageRect {
    /// Construct a normalized [`PageRect`] ensuring `x0 <= x1` and `y0 <= y1`.
    #[must_use]
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    /// Width in points.
    #[must_use]
    pub fn width(self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    /// Height in points.
    #[must_use]
    pub fn height(self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    /// Area in square points.
    #[must_use]
    pub fn area(self) -> f32 {
        self.width() * self.height()
    }

    /// Center point of the rectangle.
    #[must_use]
    pub fn center(self) -> PagePoint {
        PagePoint::new((self.x0 + self.x1) * 0.5, (self.y0 + self.y1) * 0.5)
    }

    /// Whether the point lies inside or on the boundary of this rectangle.
    #[must_use]
    pub fn contains(self, p: PagePoint) -> bool {
        p.x >= self.x0 && p.x <= self.x1 && p.y >= self.y0 && p.y <= self.y1
    }

    /// Whether two rectangles overlap with non-zero area (or touch).
    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        self.x0 <= other.x1 && self.x1 >= other.x0 && self.y0 <= other.y1 && self.y1 >= other.y0
    }

    /// Smallest rectangle enclosing both rectangles.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// A point in physical raster pixel space (top-left origin, Y pointing down).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PixelPoint {
    /// Horizontal pixel coordinate.
    pub x: f32,
    /// Vertical pixel coordinate.
    pub y: f32,
}

impl PixelPoint {
    /// Construct a new [`PixelPoint`].
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// An integer pixel bounding rectangle (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PixelRect {
    /// Left pixel column.
    pub x: u32,
    /// Top pixel row.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// A 4-corner quadrilateral ordered clockwise: `[top_left, top_right, bottom_right, bottom_left]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Quad<P> {
    /// The four corners in clockwise order.
    pub pts: [P; 4],
}

/// Clockwise page rotation specified by the PDF `/Rotate` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Rotation {
    /// 0 degrees (upright).
    #[default]
    Deg0,
    /// 90 degrees clockwise.
    Deg90,
    /// 180 degrees.
    Deg180,
    /// 270 degrees clockwise (90 degrees counter-clockwise).
    Deg270,
}

impl Rotation {
    /// Normalize an arbitrary PDF `/Rotate` integer value (multiples of 90).
    #[must_use]
    pub fn from_pdf_degrees(deg: i32) -> Self {
        match deg.rem_euclid(360) {
            90 => Self::Deg90,
            180 => Self::Deg180,
            270 => Self::Deg270,
            _ => Self::Deg0,
        }
    }

    /// Degrees clockwise as `u16` (`0`, `90`, `180`, or `270`).
    #[must_use]
    pub const fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }
}

/// Exact bidirectional coordinate converter between PDF user space, rotated
/// display page space, and raster pixel space for a single page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageTransform {
    crop: PdfRect,
    rotation: Rotation,
}

impl PageTransform {
    /// Create a transform for a page's effective CropBox and clockwise rotation.
    #[must_use]
    pub const fn new(crop: PdfRect, rotation: Rotation) -> Self {
        Self { crop, rotation }
    }

    /// Effective display dimensions `(width_pt, height_pt)` after rotation.
    #[must_use]
    pub fn display_size(&self) -> (f32, f32) {
        let w = self.crop.width();
        let h = self.crop.height();
        match self.rotation {
            Rotation::Deg0 | Rotation::Deg180 => (w, h),
            Rotation::Deg90 | Rotation::Deg270 => (h, w),
        }
    }

    /// Convert a point from PDF user space (bottom-left Y-up) to display page space (top-left Y-down).
    #[must_use]
    pub fn pdf_to_page(&self, p: PdfPoint) -> PagePoint {
        let ux = p.x - self.crop.x0;
        let uy = p.y - self.crop.y0;
        let w = self.crop.width();
        let h = self.crop.height();
        match self.rotation {
            Rotation::Deg0 => PagePoint::new(ux, h - uy),
            Rotation::Deg90 => PagePoint::new(uy, ux),
            Rotation::Deg180 => PagePoint::new(w - ux, uy),
            Rotation::Deg270 => PagePoint::new(h - uy, w - ux),
        }
    }

    /// Convert a point from display page space (top-left Y-down) back to PDF user space (bottom-left Y-up).
    #[must_use]
    pub fn page_to_pdf(&self, p: PagePoint) -> PdfPoint {
        let w = self.crop.width();
        let h = self.crop.height();
        let (ux, uy) = match self.rotation {
            Rotation::Deg0 => (p.x, h - p.y),
            Rotation::Deg90 => (p.y, p.x),
            Rotation::Deg180 => (w - p.x, p.y),
            Rotation::Deg270 => (w - p.y, h - p.x),
        };
        PdfPoint::new(self.crop.x0 + ux, self.crop.y0 + uy)
    }

    /// Convert an axis-aligned PDF rectangle into display page space.
    #[must_use]
    pub fn pdf_rect_to_page(&self, r: PdfRect) -> PageRect {
        let corners = [
            self.pdf_to_page(PdfPoint::new(r.x0, r.y0)),
            self.pdf_to_page(PdfPoint::new(r.x1, r.y0)),
            self.pdf_to_page(PdfPoint::new(r.x1, r.y1)),
            self.pdf_to_page(PdfPoint::new(r.x0, r.y1)),
        ];
        let x0 = corners.iter().map(|c| c.x).fold(f32::INFINITY, f32::min);
        let y0 = corners.iter().map(|c| c.y).fold(f32::INFINITY, f32::min);
        let x1 = corners
            .iter()
            .map(|c| c.x)
            .fold(f32::NEG_INFINITY, f32::max);
        let y1 = corners
            .iter()
            .map(|c| c.y)
            .fold(f32::NEG_INFINITY, f32::max);
        PageRect::new(x0, y0, x1, y1)
    }

    /// Convert an axis-aligned display page rectangle back into PDF user space.
    #[must_use]
    pub fn page_rect_to_pdf(&self, r: PageRect) -> PdfRect {
        let corners = [
            self.page_to_pdf(PagePoint::new(r.x0, r.y0)),
            self.page_to_pdf(PagePoint::new(r.x1, r.y0)),
            self.page_to_pdf(PagePoint::new(r.x1, r.y1)),
            self.page_to_pdf(PagePoint::new(r.x0, r.y1)),
        ];
        let x0 = corners.iter().map(|c| c.x).fold(f32::INFINITY, f32::min);
        let y0 = corners.iter().map(|c| c.y).fold(f32::INFINITY, f32::min);
        let x1 = corners
            .iter()
            .map(|c| c.x)
            .fold(f32::NEG_INFINITY, f32::max);
        let y1 = corners
            .iter()
            .map(|c| c.y)
            .fold(f32::NEG_INFINITY, f32::max);
        PdfRect::new(x0, y0, x1, y1)
    }

    /// Scale a display page point to physical pixels at `scale` (pixels per PDF point).
    #[must_use]
    pub fn page_to_pixel(p: PagePoint, scale: f32) -> PixelPoint {
        PixelPoint::new(p.x * scale, p.y * scale)
    }

    /// Map a physical pixel coordinate back to display page space at `scale`.
    #[must_use]
    pub fn pixel_to_page(p: PixelPoint, scale: f32) -> PagePoint {
        let inv = if scale > 0.0 { 1.0 / scale } else { 1.0 };
        PagePoint::new(p.x * inv, p.y * inv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_rotations_with_nonzero_cropbox() {
        let crop = PdfRect::new(36.0, 48.0, 636.0, 848.0);
        let sample = PdfPoint::new(150.25, 320.75);
        for rot in [
            Rotation::Deg0,
            Rotation::Deg90,
            Rotation::Deg180,
            Rotation::Deg270,
        ] {
            let tf = PageTransform::new(crop, rot);
            let page_pt = tf.pdf_to_page(sample);
            let back = tf.page_to_pdf(page_pt);
            assert!(
                (back.x - sample.x).abs() < 1e-4 && (back.y - sample.y).abs() < 1e-4,
                "rotation {rot:?}: expected {sample:?}, got {back:?}"
            );
            let rect = PdfRect::new(100.0, 200.0, 250.0, 260.0);
            let pr = tf.pdf_rect_to_page(rect);
            let back_r = tf.page_rect_to_pdf(pr);
            assert!((back_r.x0 - rect.x0).abs() < 1e-4);
            assert!((back_r.y0 - rect.y0).abs() < 1e-4);
            assert!((back_r.x1 - rect.x1).abs() < 1e-4);
            assert!((back_r.y1 - rect.y1).abs() < 1e-4);
        }
    }

    #[test]
    fn rotation_normalization_handles_negative_and_overflow() {
        assert_eq!(Rotation::from_pdf_degrees(-90), Rotation::Deg270);
        assert_eq!(Rotation::from_pdf_degrees(450), Rotation::Deg90);
        assert_eq!(Rotation::from_pdf_degrees(180), Rotation::Deg180);
        assert_eq!(Rotation::from_pdf_degrees(360), Rotation::Deg0);
    }
}
