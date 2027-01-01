//! WMF writer: the Eikogram Drawing Model lowered onto standard/placeable WMF
//! bytes (eikogram/eikogram-emf-ruby#212).
//!
//! The lowering is the reverse of [`super::wmf::playback`]: it walks a
//! [`Drawing`] and emits the placeable header (the canvas size and logical
//! units an inch, with its checksum), the memory metafile header, and the
//! record stream, ending with `META_EOF`. Everything the parsed stream can be
//! played back with is written in a form the existing playback accepts
//! without loss:
//!
//! * **Coordinates** — the canvas preamble anchor is applied, group
//!   transforms and per-run transforms are folded into the geometry, the
//!   canvas scale is divided out, and the result is mapped into 16-bit
//!   logical units through an anisotropic window/viewport mapping
//!   (`MM_ANISOTROPIC`, a window of the logical extent and a viewport of the
//!   canvas extent). A pre-pass measures the content's output-space extent:
//!   the viewport origin centres it in the 16-bit range and `Layout::k` picks
//!   the logical units per output unit that fit around it. `Layout::fit`
//!   scales an oversized canvas into the 16-bit range (reported as a loss).
//!   Coordinates that still leave the 16-bit range are clamped and reported.
//! * **Records and objects** — `Rectangle`, `RoundRect`, `Ellipse`, `Arc`,
//!   `Chord` and `Pie` for native shapes, `Polygon`, `PolyPolygon` and
//!   `Polyline` for flattened paths, pens and brushes created with
//!   `CreatePenIndirect`/`CreateBrushIndirect` (solid, hatched, and DIB
//!   pattern brushes), fonts with `CreateFontIndirect`, `TextOut`, and
//!   `StretchDib` for bitmaps. The object table is allocated lowest-free-slot
//!   like the parser numbers it; temporary objects are released at depth 0.
//! * **Paint** — a run's normalized [`PathPaint`] is used when it carries
//!   paint; otherwise a carried `device_paint` (the reverse lane's resolved
//!   pen and brush) is lowered, so SVG-ingested drawings paint faithfully.
//!   Custom dash patterns are cut into separate stroked polylines; miter
//!   limits other than 10, opacity, gradients, pattern/hatch fills without a
//!   definition, and path clips are reported in the [`LossReport`].
//! * **Full-report accounting** — anything the format cannot express is
//!   skipped or approximated and recorded once under a stable `wmf-lower-*`
//!   code (listed below); a drawing with only expressible content lowers
//!   with an empty report.
//!
//! Provenance: the record layouts and semantics are clean-room from the
//! MS-WMF specification; the writer design adapts Photocraft's `craft-metafile`
//! crate (`write::wmf`, MIT OR Apache-2.0) — the placeable header checksum,
//! the lowest-free-slot object discipline, curve flattening into
//! polygons/polylines, and the loss accounting style. No third-party source
//! was copied verbatim.
//!
//! # Errors
//!
//! [`drawing_to_wmf`] answers `Err(LossReport)` only when the drawing cannot
//! form a WMF at all (a non-finite, zero or negative canvas — the
//! `wmf-write-bounds` code). [`write_wmf`] additionally refuses a lowering
//! that reported any loss, mirroring [`super::drawing_to_emf`]'s faithful
//! trait contract; [`FromDrawing`] for [`crate::wmf::Document`] parses the
//! bytes through the checked WMF parser.

use std::collections::{BTreeMap, BTreeSet};

use eikogram::{
    ArcForm, ArcKind, BaselineMode, Color, DeviceBrush, DevicePaint, DeviceRect, Draw, DrawBody,
    Drawing, Fill, FillStyle, FromDrawing, HatchPatternDef, HatchStyle, ImageArrangement,
    ImageDraw, Item, LineCap, LineJoin, LossReport, Matrix, PathDraw, PathGeometry, PathProgram,
    Raster, RasterFormat, RasterPatternDef, Segment, ShapeKind, Stroke, TextAnchor, TextDraw,
    Width,
};

use crate::wmf::Document;
use crate::ParseLimits;

// ---------------------------------------------------------------------------
// Record functions (MS-WMF 2.1.1.1)
// ---------------------------------------------------------------------------

const META_EOF: u16 = 0x0000;
const META_SAVEDC: u16 = 0x001E;
const META_SETBKMODE: u16 = 0x0102;
const META_SETMAPMODE: u16 = 0x0103;
const META_SETPOLYFILLMODE: u16 = 0x0106;
const META_RESTOREDC: u16 = 0x0127;
const META_SETTEXTALIGN: u16 = 0x012E;
const META_SELECTOBJECT: u16 = 0x012D;
const META_DIBCREATEPATTERNBRUSH: u16 = 0x0142;
const META_DELETEOBJECT: u16 = 0x01F0;
const META_SETBKCOLOR: u16 = 0x0201;
const META_SETTEXTCOLOR: u16 = 0x0209;
const META_SETWINDOWORG: u16 = 0x020B;
const META_SETWINDOWEXT: u16 = 0x020C;
const META_SETVIEWPORTORG: u16 = 0x020D;
const META_SETVIEWPORTEXT: u16 = 0x020E;
const META_CREATEPENINDIRECT: u16 = 0x02FA;
const META_CREATEFONTINDIRECT: u16 = 0x02FB;
const META_CREATEBRUSHINDIRECT: u16 = 0x02FC;
const META_POLYGON: u16 = 0x0324;
const META_POLYLINE: u16 = 0x0325;
const META_INTERSECTCLIPRECT: u16 = 0x0416;
const META_ELLIPSE: u16 = 0x0418;
const META_RECTANGLE: u16 = 0x041B;
const META_ROUNDRECT: u16 = 0x061C;
const META_POLYPOLYGON: u16 = 0x0538;
const META_TEXTOUT: u16 = 0x0521;
const META_ARC: u16 = 0x0817;
const META_PIE: u16 = 0x081A;
const META_CHORD: u16 = 0x0830;
const META_STRETCHDIB: u16 = 0x0F43;

/// `MM_ANISOTROPIC`.
const MM_ANISOTROPIC: u16 = 8;
/// `TRANSPARENT`/`OPAQUE` background modes.
const TRANSPARENT: u16 = 1;
const OPAQUE: u16 = 2;
/// Stock `NULL_BRUSH` and `NULL_PEN`.
const STOCK_NULL_BRUSH: u16 = 0x8005;
const STOCK_NULL_PEN: u16 = 0x8008;
/// `R2_COPYPEN` (the default), `ALTERNATE` polygon fill mode.
const SRCCOPY: u32 = 0x00CC_0020;
/// The placeable header key.
const PLACEABLE_KEY: u32 = 0x9AC6_CDD7;
/// The largest 16-bit signed coordinate.
const MAX_I16: f64 = 32767.0;
/// The most logical units per output unit. Keeping `96 * k` inside the
/// placeable header's 16-bit `Inch` field bounds the precision multiplier.
const MAX_PRECISION: i32 = 682;
/// Most points one `Polygon`/`Polyline` record carries (the parser's count
/// limit is `i16::MAX`).
const MAX_CONTOUR_POINTS: usize = 32767;
/// Most points one `PolyPolygon` chunk carries.
const MAX_CHUNK_POINTS: usize = 32767;
/// Most dash segments one stroke is cut into before it is drawn solid.
const MAX_DASHES: usize = 100_000;
/// Most pixels a raster payload may carry (bounds the decoded RGBA and DIB).
const MAX_IMAGE_PIXELS: u64 = 4_194_304;
/// Flattening tolerance in logical units.
const FLATNESS_LOGICAL: f64 = 0.25;
/// Output-space flattening tolerance range.
const MIN_FLATNESS_OUT: f64 = 0.005;

// ---------------------------------------------------------------------------
// Loss codes
// ---------------------------------------------------------------------------

/// The error code for a drawing whose canvas cannot form a WMF.
pub const LOSS_WRITE_BOUNDS: &str = "wmf-write-bounds";
/// The canvas repair/alias flags, or an oversized canvas, could not be
/// carried; the canvas was clamped/scaled into the 16-bit extent.
pub const LOSS_CANVAS: &str = "wmf-lower-canvas";
/// A non-finite or out-of-range coordinate was skipped or clamped.
pub const LOSS_COORDINATE: &str = "wmf-lower-coordinate";
/// A run/group transform could not be carried faithfully (text rotation,
/// clip rotation, an open contour closed by a fill, ...).
pub const LOSS_TRANSFORM: &str = "wmf-lower-transform";
/// A clip definition or rectangle could not be carried.
pub const LOSS_CLIP: &str = "wmf-lower-clip";
/// A state push/pop could not be balanced.
pub const LOSS_STATE: &str = "wmf-lower-state";
/// A run carried no paint and was dropped.
pub const LOSS_PAINT: &str = "wmf-lower-paint";
/// A gradient fill was dropped.
pub const LOSS_FILL: &str = "wmf-lower-fill";
/// A pattern or hatch brush/reference could not be created or resolved.
pub const LOSS_PATTERN: &str = "wmf-lower-pattern";
/// Opacity (run, fill, stroke, or raster alpha) was dropped: WMF carries no
/// alpha; translucent rasters are composited over white.
pub const LOSS_OPACITY: &str = "wmf-lower-opacity";
/// A stroke fact (miter limit, odd width, custom dash on a shape) was
/// approximated or dropped.
pub const LOSS_STROKE: &str = "wmf-lower-stroke";
/// A custom dash pattern was cut into stroked segments (or drawn solid).
pub const LOSS_DASH: &str = "wmf-lower-dash";
/// A text fact (charset, rotation, height, face, weight) was approximated or
/// the run was dropped.
pub const LOSS_TEXT: &str = "wmf-lower-text";
/// A raster image could not be lowered (JPEG, oversized, undecodable) or was
/// turned upright into its bounding box.
pub const LOSS_IMAGE: &str = "wmf-lower-image";
/// A path was dropped or thinned (no geometry, degenerate, too many points).
pub const LOSS_PATH: &str = "wmf-lower-path";
/// The WMF object table filled; the remaining drawing was skipped.
pub const LOSS_OBJECTS: &str = "wmf-lower-objects";

// ---------------------------------------------------------------------------
// Public results and entry points
// ---------------------------------------------------------------------------

/// The result of a drawing-to-WMF lowering: the WMF bytes together with the
/// report of everything WMF could not express faithfully.
#[derive(Clone, Debug, PartialEq)]
pub struct LoweredWmf {
    pub bytes: Vec<u8>,
    pub loss: LossReport,
}

/// Lowers `drawing` into a placeable WMF, returning the bytes even when the
/// lowering is lossy together with its [`LossReport`].
///
/// # Errors
///
/// Returns a [`LossReport`] (code [`LOSS_WRITE_BOUNDS`]) only when the
/// drawing's canvas is not a finite, positive area and therefore cannot form
/// a WMF.
pub fn drawing_to_wmf(drawing: &Drawing) -> Result<LoweredWmf, LossReport> {
    Writer::lower(drawing)
}

/// Lowers `drawing` into placeable WMF bytes, refusing any loss.
///
/// # Errors
///
/// Returns the [`LossReport`] listing everything WMF cannot express
/// faithfully, or the canvas refusal (`wmf-write-bounds`).
pub fn write_wmf(drawing: &Drawing) -> Result<Vec<u8>, LossReport> {
    let lowered = drawing_to_wmf(drawing)?;
    if lowered.loss.is_faithful() {
        Ok(lowered.bytes)
    } else {
        Err(lowered.loss)
    }
}

impl FromDrawing for Document {
    fn from_drawing(drawing: &Drawing) -> Result<Self, LossReport> {
        let lowered = drawing_to_wmf(drawing)?;
        if !lowered.loss.is_faithful() {
            return Err(lowered.loss);
        }
        crate::wmf::parse(&lowered.bytes, &ParseLimits::default())
            .map_err(|failure| LossReport::loss("wmf-parse", failure.to_string()))
    }
}

// ---------------------------------------------------------------------------
// Layout: Drawing coordinates -> output space -> 16-bit logical units
// ---------------------------------------------------------------------------

/// A point transform for one drawn run: normalizes stored coordinates by the
/// run's effective scale, adds the run origin, applies the run's world
/// transform and the open groups' transforms, adds the canvas preamble, then
/// maps into logical units for the window/viewport mapping.
#[derive(Clone, Copy)]
struct Layout {
    effective_scale: f64,
    origin: (f64, f64),
    world: Matrix,
    group: Matrix,
    preamble: (f64, f64),
    fit: f64,
    k: f64,
    /// The viewport origin (logical-unit shift) applied by the prelude; it
    /// centres the content extent inside the 16-bit logical range.
    vp_org: (f64, f64),
}

impl Layout {
    fn norm(&self, x: f64, y: f64) -> (f64, f64) {
        (
            x / self.effective_scale + self.origin.0,
            y / self.effective_scale + self.origin.1,
        )
    }

    fn out_from_norm(&self, p: (f64, f64)) -> (f64, f64) {
        let world = apply(&self.world, p.0, p.1);
        let group = apply(&self.group, world.0, world.1);
        (group.0 + self.preamble.0, group.1 + self.preamble.1)
    }

    fn out_point(&self, x: f64, y: f64) -> (f64, f64) {
        self.out_from_norm(self.norm(x, y))
    }

    /// The linear part of the combined world-then-group transform.
    fn linear(&self) -> Matrix {
        let total = compose(&self.world, &self.group);
        Matrix {
            m11: total.m11,
            m12: total.m12,
            m21: total.m21,
            m22: total.m22,
            dx: 0.0,
            dy: 0.0,
        }
    }

    fn axis_aligned(&self) -> bool {
        let linear = self.linear();
        let scale = linear
            .m11
            .abs()
            .max(linear.m12.abs())
            .max(linear.m21.abs())
            .max(linear.m22.abs())
            .max(1.0);
        linear.m12.abs() <= 1e-9 * scale && linear.m21.abs() <= 1e-9 * scale
    }

    fn linear_scale(&self) -> f64 {
        let linear = self.linear();
        (linear.m11 * linear.m11 + linear.m12 * linear.m12)
            .sqrt()
            .max((linear.m21 * linear.m21 + linear.m22 * linear.m22).sqrt())
            .max(1e-12)
    }

    /// Maps an output-space point to 16-bit logical units, reporting whether
    /// the value had to be clamped.
    fn logical_of_out(&self, p: (f64, f64)) -> ([i16; 2], bool) {
        let x = ((p.0 * self.fit - self.vp_org.0) * self.k).round();
        let y = ((p.1 * self.fit - self.vp_org.1) * self.k).round();
        let clamped = !x.is_finite()
            || !y.is_finite()
            || x < -32768.0
            || x > MAX_I16
            || y < -32768.0
            || y > MAX_I16;
        ([clamp_i16(x), clamp_i16(y)], clamped)
    }

    /// A positive dimension in output space mapped to logical units (rounded,
    /// at least 1, capped at the 16-bit maximum).
    fn logical_dim(&self, d: f64) -> i16 {
        let value = (d.abs() * self.fit * self.k).round();
        if !value.is_finite() || value < 1.0 {
            1
        } else if value > MAX_I16 {
            i16::MAX
        } else {
            value as i16
        }
    }

    fn dim_clamped(&self, d: f64) -> bool {
        let value = (d.abs() * self.fit * self.k).round();
        !value.is_finite() || value > MAX_I16
    }
}

/// The output-space bounding box of everything a drawing's items will emit
/// (after the canvas preamble, run origins, world transforms and open group
/// transforms, before the canvas fit and the logical-unit precision
/// multiplier). Used to centre the content inside the 16-bit logical range
/// and to choose how many logical units per output unit fit around it.
fn content_bounds(
    drawing: &Drawing,
    canvas_scale: f64,
    preamble: (f64, f64),
) -> Option<(f64, f64, f64, f64)> {
    fn include(bounds: &mut Option<(f64, f64, f64, f64)>, point: (f64, f64)) {
        if point.0.is_finite() && point.1.is_finite() {
            *bounds = Some(match *bounds {
                Some((left, top, right, bottom)) => (
                    left.min(point.0),
                    top.min(point.1),
                    right.max(point.0),
                    bottom.max(point.1),
                ),
                None => (point.0, point.1, point.0, point.1),
            });
        }
    }
    fn include_box(
        bounds: &mut Option<(f64, f64, f64, f64)>,
        layout: &Layout,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        for (px, py) in [
            (x, y),
            (x + width, y),
            (x + width, y + height),
            (x, y + height),
        ] {
            include(bounds, layout.out_point(px, py));
        }
    }
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    let mut transform = Matrix::identity();
    let mut stack: Vec<Matrix> = Vec::new();
    for item in &drawing.items {
        match item {
            Item::GroupOpen { transform: opened } => {
                let mut normalized = *opened;
                if canvas_scale != 1.0 {
                    normalized.dx /= canvas_scale;
                    normalized.dy /= canvas_scale;
                }
                stack.push(transform);
                transform = compose(&normalized, &transform);
            }
            Item::GroupClose => {
                transform = stack.pop().unwrap_or_else(Matrix::identity);
            }
            Item::Draw(draw) => {
                let raw_scale = draw
                    .scale
                    .filter(|scale| *scale >= 1)
                    .unwrap_or(canvas_scale as u64);
                let effective_scale = raw_scale.max(1) as f64;
                let origin = draw
                    .origin
                    .map(|origin| {
                        (
                            origin.x as f64 / effective_scale,
                            origin.y as f64 / effective_scale,
                        )
                    })
                    .unwrap_or((0.0, 0.0));
                let layout = Layout {
                    effective_scale,
                    origin,
                    world: draw.world_transform.unwrap_or_else(Matrix::identity),
                    group: transform,
                    preamble,
                    fit: 1.0,
                    k: 1.0,
                    vp_org: (0.0, 0.0),
                };
                match &draw.body {
                    DrawBody::Shape(shape) => match shape.kind {
                        ShapeKind::Rect {
                            x,
                            y,
                            width,
                            height,
                        } => include_box(&mut bounds, &layout, x, y, width, height),
                        ShapeKind::RoundedRect {
                            x,
                            y,
                            width,
                            height,
                            ..
                        } => include_box(&mut bounds, &layout, x, y, width, height),
                        ShapeKind::Ellipse { cx, cy, rx, ry } => {
                            include_box(&mut bounds, &layout, cx - rx, cy - ry, 2.0 * rx, 2.0 * ry);
                        }
                    },
                    DrawBody::Path(path) => {
                        let mut current = (0.0, 0.0);
                        for segment in &path.geometry.segments {
                            match *segment {
                                Segment::MoveTo { x, y } | Segment::LineTo { x, y } => {
                                    current = (x, y);
                                    include(&mut bounds, layout.out_point(x, y));
                                }
                                Segment::CubicTo {
                                    x1,
                                    y1,
                                    x2,
                                    y2,
                                    x,
                                    y,
                                } => {
                                    include(&mut bounds, layout.out_point(x1, y1));
                                    include(&mut bounds, layout.out_point(x2, y2));
                                    include(&mut bounds, layout.out_point(x, y));
                                    current = (x, y);
                                }
                                Segment::ArcTo {
                                    rx,
                                    ry,
                                    rotation,
                                    large,
                                    sweep,
                                    x,
                                    y,
                                } => {
                                    include(&mut bounds, layout.out_point(current.0, current.1));
                                    if let Some(params) = arc_parameters(
                                        current,
                                        rx.abs(),
                                        ry.abs(),
                                        rotation,
                                        large,
                                        sweep,
                                        (x, y),
                                    ) {
                                        include_box(
                                            &mut bounds,
                                            &layout,
                                            params.cx - params.rx,
                                            params.cy - params.ry,
                                            2.0 * params.rx,
                                            2.0 * params.ry,
                                        );
                                    } else {
                                        include_box(
                                            &mut bounds,
                                            &layout,
                                            current.0 - rx.abs(),
                                            current.1 - ry.abs(),
                                            2.0 * rx.abs(),
                                            2.0 * ry.abs(),
                                        );
                                    }
                                    include(&mut bounds, layout.out_point(x, y));
                                    current = (x, y);
                                }
                                Segment::Close => {}
                            }
                        }
                    }
                    DrawBody::Text(text) => {
                        if text.x.is_finite() && text.y.is_finite() {
                            let anchor = layout.out_point(text.x, text.y);
                            let height = (text.font_height / layout.effective_scale).abs().max(1.0);
                            let width =
                                (text.content.chars().count() as f64 * height * 0.6).max(height);
                            for corner in [
                                (anchor.0 - height, anchor.1 - 2.0 * height),
                                (anchor.0 + width + height, anchor.1 - 2.0 * height),
                                (anchor.0 + width + height, anchor.1 + 2.0 * height),
                                (anchor.0 - height, anchor.1 + 2.0 * height),
                            ] {
                                include(&mut bounds, corner);
                            }
                        }
                    }
                    DrawBody::Image(image) => {
                        let (x, y, width, height) = match &image.arrangement {
                            ImageArrangement::Calibrated {
                                width,
                                height,
                                x,
                                y,
                            }
                            | ImageArrangement::Placed {
                                x,
                                y,
                                width,
                                height,
                            } => (*x, *y, *width, *height),
                            ImageArrangement::BodyBounds {
                                x,
                                y,
                                width,
                                height,
                            } => (*x as f64, *y, *width as f64, *height as f64),
                            ImageArrangement::Device {
                                destination,
                                extent,
                                ..
                            } => (
                                destination.x as f64,
                                destination.y as f64,
                                extent.x as f64,
                                extent.y as f64,
                            ),
                        };
                        include_box(&mut bounds, &layout, x, y, width, height);
                    }
                    DrawBody::BareRect(rect) => {
                        if let (Ok(x), Ok(y), Ok(width), Ok(height)) = (
                            rect.x.parse::<f64>(),
                            rect.y.parse::<f64>(),
                            rect.width.parse::<f64>(),
                            rect.height.parse::<f64>(),
                        ) {
                            let local = Layout {
                                effective_scale: 1.0,
                                origin: (0.0, 0.0),
                                world: Matrix::identity(),
                                group: transform,
                                preamble,
                                fit: 1.0,
                                k: 1.0,
                                vp_org: (0.0, 0.0),
                            };
                            include_box(&mut bounds, &local, x, y, width, height);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    bounds
}

fn clamp_i16(value: f64) -> i16 {
    if !value.is_finite() {
        0
    } else if value >= MAX_I16 {
        i16::MAX
    } else if value <= -32768.0 {
        i16::MIN
    } else {
        value as i16
    }
}

/// Applies `matrix` in the SVG row-vector convention:
/// `x' = x*m11 + y*m21 + dx`, `y' = x*m12 + y*m22 + dy`.
fn apply(matrix: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (
        x * matrix.m11 + y * matrix.m21 + matrix.dx,
        x * matrix.m12 + y * matrix.m22 + matrix.dy,
    )
}

/// Composes two row-vector matrices: the result applies `first`, then
/// `second` (the SVG transform-list convention).
fn compose(first: &Matrix, second: &Matrix) -> Matrix {
    Matrix {
        m11: first.m11 * second.m11 + first.m12 * second.m21,
        m12: first.m11 * second.m12 + first.m12 * second.m22,
        m21: first.m21 * second.m11 + first.m22 * second.m21,
        m22: first.m21 * second.m12 + first.m22 * second.m22,
        dx: first.dx * second.m11 + first.dy * second.m21 + second.dx,
        dy: first.dx * second.m12 + first.dy * second.m22 + second.dy,
    }
}

// ---------------------------------------------------------------------------
// Writer state and object table
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
struct PenKey {
    style: u16,
    width: i16,
    color: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BrushKey {
    style: u16,
    color: u32,
    hatch: u16,
}

#[derive(Clone, PartialEq, Eq)]
struct FontKey {
    height: i16,
    escapement: i16,
    weight: i16,
    italic: u8,
    underline: u8,
    strikeout: u8,
    face: [u8; 32],
}

/// The device-context selections the writer tracks so it can skip redundant
/// state records and restore them across `SaveDC`/`RestoreDC`.
#[derive(Clone)]
struct DcState {
    pen: u16,
    brush: u16,
    font: Option<u16>,
    text_color: u32,
    text_align: u16,
    bk_mode: u16,
    bk_color: u32,
}

impl DcState {
    fn initial() -> Self {
        DcState {
            // GDI's default device context: a black stock pen, a white stock
            // brush, the default font, black text, opaque white background.
            pen: 0x8007,
            brush: 0x8000,
            font: None,
            text_color: 0,
            text_align: 0,
            bk_mode: OPAQUE,
            bk_color: 0x00FF_FFFF,
        }
    }
}

#[derive(Clone)]
enum FillSpec {
    Solid(Color),
    Hatch(HatchPatternDef),
    Pattern(u32),
}

#[derive(Clone)]
enum DashChoice {
    Solid,
    /// A built-in WMF pen style (`PS_DASH`..`PS_DASHDOTDOT`, kinds 1..=4).
    PenKind(u16),
    /// A custom pattern cut into separate stroked polylines.
    Custom(Vec<f64>),
}

#[derive(Clone)]
struct StrokeSpec {
    color: Color,
    width_logical: i16,
    style_bits: u16,
    dash: DashChoice,
}

#[derive(Clone, Default)]
struct PaintSpec {
    fill: Option<FillSpec>,
    stroke: Option<StrokeSpec>,
}

/// One flattened contour in output space.
struct Contour {
    points: Vec<(f64, f64)>,
    closed: bool,
}

struct Writer {
    records: Vec<u8>,
    max_record: u32,
    slots: Vec<bool>,
    dc: DcState,
    dc_stack: Vec<DcState>,
    pen_cache: Option<(u16, PenKey)>,
    brush_cache: Option<(u16, BrushKey)>,
    font_cache: Option<(u16, FontKey)>,
    pattern_slots: BTreeMap<u32, u16>,
    k: f64,
    fit: f64,
    vp_org: (f64, f64),
    preamble: (f64, f64),
    canvas_scale: f64,
    clips: BTreeMap<u32, eikogram::ClipShape>,
    raster_patterns: BTreeMap<u32, RasterPatternDef>,
    hatch_patterns: BTreeMap<String, HatchPatternDef>,
    transform: Matrix,
    transform_stack: Vec<Matrix>,
    last_clip_bracket: Option<DeviceRect>,
    loss: LossReport,
    seen_codes: BTreeSet<&'static str>,
}

impl Writer {
    fn lower(drawing: &Drawing) -> Result<LoweredWmf, LossReport> {
        let canvas = &drawing.canvas;
        if !canvas.width.is_finite()
            || !canvas.height.is_finite()
            || canvas.width <= 0.0
            || canvas.height <= 0.0
        {
            return Err(LossReport::loss(
                LOSS_WRITE_BOUNDS,
                format!(
                    "canvas dimensions {} x {} cannot form a WMF",
                    canvas.width, canvas.height
                ),
            ));
        }
        let max_side = canvas.width.max(canvas.height);
        let fit = if max_side > MAX_I16 {
            MAX_I16 / max_side
        } else {
            1.0
        };
        let width = (canvas.width * fit).round().clamp(1.0, MAX_I16) as i16;
        let height = (canvas.height * fit).round().clamp(1.0, MAX_I16) as i16;
        let canvas_scale = if canvas.scale > 1 {
            canvas.scale as f64
        } else {
            1.0
        };
        let preamble = (canvas.preamble.tx, canvas.preamble.ty);
        // Centre the drawn content's output-space extent inside the 16-bit
        // logical range with the viewport origin, then pick the precision
        // multiplier so the extent fits around it. Content that is only
        // slightly outside the canvas (or a fixture with extreme source
        // coordinates) is shifted rather than clamped; truly out-of-range
        // content is clamped and reported.
        let (mut min_x, mut min_y, mut max_x, mut max_y) =
            content_bounds(drawing, canvas_scale, preamble).unwrap_or((0.0, 0.0, 0.0, 0.0));
        min_x *= fit;
        min_y *= fit;
        max_x *= fit;
        max_y *= fit;
        let center_x = (min_x + max_x) / 2.0;
        let center_y = (min_y + max_y) / 2.0;
        let vp_x = if center_x.is_finite() {
            center_x.round().clamp(-32768.0, 32767.0) as i16
        } else {
            0
        };
        let vp_y = if center_y.is_finite() {
            center_y.round().clamp(-32768.0, 32767.0) as i16
        } else {
            0
        };
        let dev_x = (min_x - f64::from(vp_x))
            .abs()
            .max((max_x - f64::from(vp_x)).abs());
        let dev_y = (min_y - f64::from(vp_y))
            .abs()
            .max((max_y - f64::from(vp_y)).abs());
        let max_dev = dev_x.max(dev_y);
        let extent_k = if max_dev.is_finite() && max_dev > 0.0 {
            (MAX_I16 / max_dev).floor() as i32
        } else {
            MAX_PRECISION
        };
        let k = (32767 / i32::from(width))
            .min(32767 / i32::from(height))
            .min(MAX_PRECISION)
            .min(extent_k.max(1))
            .max(1);

        // Pre-scan the definitions so fills can resolve references that are
        // defined later in the item list.
        let mut clips = BTreeMap::new();
        let mut raster_patterns = BTreeMap::new();
        let mut hatch_patterns = BTreeMap::new();
        for item in &drawing.items {
            match item {
                Item::DefineClip(def) => {
                    clips.insert(def.id, def.shape.clone());
                }
                Item::DefineRasterPattern(def) => {
                    raster_patterns.insert(def.id, def.clone());
                }
                Item::DefineHatchPattern(def) => {
                    hatch_patterns.insert(def.id.clone(), def.clone());
                }
                _ => {}
            }
        }

        let mut writer = Writer {
            records: Vec::new(),
            max_record: 0,
            slots: Vec::new(),
            dc: DcState::initial(),
            dc_stack: Vec::new(),
            pen_cache: None,
            brush_cache: None,
            font_cache: None,
            pattern_slots: BTreeMap::new(),
            k: f64::from(k),
            fit,
            vp_org: (f64::from(vp_x), f64::from(vp_y)),
            preamble,
            canvas_scale,
            clips,
            raster_patterns,
            hatch_patterns,
            transform: Matrix::identity(),
            transform_stack: Vec::new(),
            last_clip_bracket: None,
            loss: LossReport::faithful(),
            seen_codes: BTreeSet::new(),
        };

        if fit < 1.0 {
            writer.note(
                LOSS_CANVAS,
                format!(
                    "canvas {} x {} exceeds the 16-bit WMF extent and was scaled to {width} x {height}",
                    canvas.width, canvas.height
                ),
            );
        }
        if canvas.degenerate_y_repair {
            writer.note(
                LOSS_CANVAS,
                "the broken-Y canvas repair flag cannot be carried into WMF",
            );
        }
        if canvas.alias_namespace {
            writer.note(
                LOSS_CANVAS,
                "the SVG alias-namespace flag cannot be carried into WMF",
            );
        }

        writer.prelude(width, height, k, vp_x, vp_y);
        writer.walk(drawing);

        writer.record(META_EOF, |_| {});

        let bytes = writer.finish(width, height, k as u16);
        Ok(LoweredWmf {
            bytes,
            loss: writer.loss,
        })
    }

    fn prelude(&mut self, width: i16, height: i16, k: i32, vp_x: i16, vp_y: i16) {
        // MM_ANISOTROPIC with a window of the logical extent and a viewport of
        // the canvas extent: playback maps logical units back to canvas units
        // by dividing by k.
        self.record(META_SETMAPMODE, |body| push_u16(body, MM_ANISOTROPIC));
        self.record(META_SETWINDOWORG, |body| {
            push_i16(body, 0);
            push_i16(body, 0);
        });
        self.record(META_SETWINDOWEXT, |body| {
            // The wire order is Y then X.
            push_i16(body, (i32::from(height) * k) as i16);
            push_i16(body, (i32::from(width) * k) as i16);
        });
        if vp_x != 0 || vp_y != 0 {
            // The viewport origin centres the content extent in the 16-bit
            // logical range; playback adds it back after dividing by k.
            self.record(META_SETVIEWPORTORG, |body| {
                push_i16(body, vp_y);
                push_i16(body, vp_x);
            });
        }
        self.record(META_SETVIEWPORTEXT, |body| {
            push_i16(body, height);
            push_i16(body, width);
        });
        self.record(META_SETBKMODE, |body| push_u16(body, TRANSPARENT));
        self.dc.bk_mode = TRANSPARENT;
        self.record(META_SETPOLYFILLMODE, |body| push_u16(body, 1));
    }

    fn finish(&self, width: i16, height: i16, k: u16) -> Vec<u8> {
        let total_words = 9u32 + (self.records.len() / 2) as u32;
        let object_count = self.slots.len().min(usize::from(u16::MAX)) as u16;
        let inch = (96u32.saturating_mul(u32::from(k))).min(u32::from(u16::MAX)) as u16;

        let mut out = Vec::with_capacity(22 + 18 + self.records.len());
        // Placeable header.
        out.extend_from_slice(&PLACEABLE_KEY.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // handle
        for value in [0i16, 0i16, width, height] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&inch.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // reserved
        let checksum = placeable_checksum(&out);
        out.extend_from_slice(&checksum.to_le_bytes());
        // Standard metafile header: a memory metafile of 9 words, version 3.
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&9u16.to_le_bytes());
        out.extend_from_slice(&0x0300u16.to_le_bytes());
        out.extend_from_slice(&total_words.to_le_bytes());
        out.extend_from_slice(&object_count.to_le_bytes());
        out.extend_from_slice(&self.max_record.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&self.records);
        out
    }

    fn note(&mut self, code: &'static str, detail: impl Into<String>) {
        if self.seen_codes.insert(code) {
            self.loss.push(code, detail);
        }
    }

    fn record(&mut self, function: u16, body: impl FnOnce(&mut Vec<u8>)) {
        let start = self.records.len();
        self.records.extend_from_slice(&[0u8; 4]);
        self.records.extend_from_slice(&function.to_le_bytes());
        body(&mut self.records);
        if self.records.len() % 2 != 0 {
            self.records.push(0);
        }
        let words = u32::try_from((self.records.len() - start) / 2).unwrap_or(u32::MAX);
        self.records[start..start + 4].copy_from_slice(&words.to_le_bytes());
        self.max_record = self.max_record.max(words);
    }

    // --- object table ------------------------------------------------------

    fn alloc(&mut self) -> Option<u16> {
        let index = match self.slots.iter().position(|taken| !taken) {
            Some(index) => index,
            None => {
                if self.slots.len() >= usize::from(u16::MAX) {
                    return None;
                }
                self.slots.push(false);
                self.slots.len() - 1
            }
        };
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = true;
        }
        let index = index as u16;
        if index == u16::MAX {
            None
        } else {
            Some(index)
        }
    }

    fn free_slot(&mut self, slot: u16) {
        if let Some(entry) = self.slots.get_mut(usize::from(slot)) {
            *entry = false;
        }
    }

    fn select(&mut self, slot: u16) {
        self.record(META_SELECTOBJECT, |body| push_u16(body, slot));
    }

    fn select_pen(&mut self, slot: u16) {
        if self.dc.pen != slot {
            self.select(slot);
            self.dc.pen = slot;
        }
    }

    fn select_brush(&mut self, slot: u16) {
        if self.dc.brush != slot {
            self.select(slot);
            self.dc.brush = slot;
        }
    }

    fn select_font(&mut self, slot: u16) {
        if self.dc.font != Some(slot) {
            self.select(slot);
            self.dc.font = Some(slot);
        }
    }

    fn use_pen(&mut self, key: PenKey) -> bool {
        if let Some((slot, cached)) = self.pen_cache {
            if cached == key {
                self.select_pen(slot);
                return true;
            }
        }
        if let Some((old, _)) = self.pen_cache.take() {
            if self.dc_stack.is_empty() {
                self.select_pen(STOCK_NULL_PEN);
                self.record(META_DELETEOBJECT, |body| push_u16(body, old));
                self.free_slot(old);
            }
        }
        let Some(slot) = self.alloc() else {
            self.note(
                LOSS_OBJECTS,
                "the WMF object table is full; the pen could not be created",
            );
            return false;
        };
        self.record(META_CREATEPENINDIRECT, |body| {
            push_u16(body, key.style);
            push_i16(body, key.width);
            push_i16(body, 0);
            push_u32(body, key.color);
        });
        self.select_pen(slot);
        self.pen_cache = Some((slot, key));
        true
    }

    fn use_brush(&mut self, key: BrushKey) -> bool {
        if let Some((slot, cached)) = self.brush_cache {
            if cached == key {
                self.select_brush(slot);
                return true;
            }
        }
        if let Some((old, _)) = self.brush_cache.take() {
            if self.dc_stack.is_empty() {
                self.select_brush(STOCK_NULL_BRUSH);
                self.record(META_DELETEOBJECT, |body| push_u16(body, old));
                self.free_slot(old);
            }
        }
        let Some(slot) = self.alloc() else {
            self.note(
                LOSS_OBJECTS,
                "the WMF object table is full; the brush could not be created",
            );
            return false;
        };
        self.record(META_CREATEBRUSHINDIRECT, |body| {
            push_u16(body, key.style);
            push_u32(body, key.color);
            push_u16(body, key.hatch);
        });
        self.select_brush(slot);
        self.brush_cache = Some((slot, key));
        true
    }

    fn use_font(&mut self, key: &FontKey) -> bool {
        if let Some((slot, cached)) = &self.font_cache {
            if cached == key {
                let slot = *slot;
                self.select_font(slot);
                return true;
            }
        }
        let Some(slot) = self.alloc() else {
            self.note(
                LOSS_OBJECTS,
                "the WMF object table is full; the font could not be created",
            );
            return false;
        };
        self.record(META_CREATEFONTINDIRECT, |body| {
            push_i16(body, key.height);
            push_i16(body, 0);
            push_i16(body, key.escapement);
            push_i16(body, 0);
            push_i16(body, key.weight);
            body.push(key.italic);
            body.push(key.underline);
            body.push(key.strikeout);
            body.push(0); // ANSI character set (Windows-1252 bytes)
            body.extend_from_slice(&[0, 0, 0, 0]); // precision/quality/pitch
            body.extend_from_slice(&key.face);
        });
        self.select_font(slot);
        if let Some((old, _)) = self.font_cache.take() {
            if self.dc_stack.is_empty() {
                self.record(META_DELETEOBJECT, |body| push_u16(body, old));
                self.free_slot(old);
            }
        }
        self.font_cache = Some((slot, key.clone()));
        true
    }

    fn save_dc(&mut self) {
        self.record(META_SAVEDC, |_| {});
        self.dc_stack.push(self.dc.clone());
    }

    fn restore_dc(&mut self) -> bool {
        let Some(previous) = self.dc_stack.pop() else {
            return false;
        };
        self.record(META_RESTOREDC, |body| push_i16(body, -1));
        self.dc = previous;
        true
    }

    // --- item walk ---------------------------------------------------------

    fn walk(&mut self, drawing: &Drawing) {
        for item in &drawing.items {
            match item {
                Item::GroupOpen { transform } => {
                    let mut normalized = *transform;
                    if self.canvas_scale != 1.0 {
                        normalized.dx /= self.canvas_scale;
                        normalized.dy /= self.canvas_scale;
                    }
                    self.transform_stack.push(self.transform);
                    self.transform = compose(&normalized, &self.transform);
                }
                Item::GroupClose => {
                    self.transform = self.transform_stack.pop().unwrap_or_else(Matrix::identity);
                }
                Item::StatePush => self.save_dc(),
                Item::StatePop => {
                    if !self.restore_dc() {
                        self.note(
                            LOSS_STATE,
                            "a state pop has no matching state push; ignored",
                        );
                    }
                }
                Item::DefineClip(_) | Item::DefineHatchPattern(_) => {}
                Item::DefineRasterPattern(def) => {
                    // Create the pattern brush where the definition appears so
                    // playback's pattern numbering follows the definition order.
                    if !self.pattern_slots.contains_key(&def.id) {
                        self.try_create_pattern_brush(def, false);
                    }
                }
                Item::ClipRectangle(rect) => {
                    self.emit_intersect_clip(*rect);
                }
                Item::ClipReset => {
                    self.note(
                        LOSS_CLIP,
                        "a clip reset has no WMF record; the current clip is kept",
                    );
                }
                Item::ClipFromPath => {
                    self.note(LOSS_CLIP, "a path clip cannot be carried by WMF");
                }
                Item::Draw(draw) => self.draw(draw),
            }
        }
    }

    fn draw(&mut self, draw: &Draw) {
        let raw_scale = draw
            .scale
            .filter(|scale| *scale >= 1)
            .unwrap_or(self.canvas_scale as u64);
        let effective_scale = raw_scale.max(1) as f64;
        let origin = draw
            .origin
            .map(|origin| {
                (
                    origin.x as f64 / effective_scale,
                    origin.y as f64 / effective_scale,
                )
            })
            .unwrap_or((0.0, 0.0));
        let layout = Layout {
            effective_scale,
            origin,
            world: draw.world_transform.unwrap_or_else(Matrix::identity),
            group: self.transform,
            preamble: self.preamble,
            fit: self.fit,
            k: self.k,
            vp_org: self.vp_org,
        };

        // Resolve the clip bracket: a run's device rectangle and/or a defined
        // bounds clip are intersected into one rectangular clip scope.
        let mut clip_box: Option<(f64, f64, f64, f64)> = None;
        if let Some(rect) = draw.clip_bracket {
            clip_box = Some((
                rect.left as f64,
                rect.top as f64,
                rect.right as f64,
                rect.bottom as f64,
            ));
            self.last_clip_bracket = Some(rect);
        } else if draw.clip_join {
            if let Some(rect) = self.last_clip_bracket {
                clip_box = Some((
                    rect.left as f64,
                    rect.top as f64,
                    rect.right as f64,
                    rect.bottom as f64,
                ));
            }
        } else {
            self.last_clip_bracket = None;
        }
        if let Some(id) = draw.paint.clip {
            match self.clips.get(&id).cloned() {
                Some(eikogram::ClipShape::Bounds(geometry)) => {
                    if let Some(bounds) = geometry_bounds(&geometry) {
                        clip_box = Some(match clip_box {
                            Some(current) => intersect_boxes(current, bounds),
                            None => bounds,
                        });
                    }
                }
                Some(eikogram::ClipShape::Path(_)) => self.note(
                    LOSS_CLIP,
                    format!("clip {id} is a path clip; WMF carries rectangular clips only"),
                ),
                None => self.note(
                    LOSS_CLIP,
                    format!("a drawn run references undefined clip id {id}"),
                ),
            }
        }

        let bracket = clip_box.and_then(|bounds| self.clip_rect_logical(bounds));
        let opened = bracket.is_some();
        if let Some((low, high)) = bracket {
            self.save_dc();
            self.record(META_INTERSECTCLIPRECT, |body| {
                push_i16(body, high[1]); // bottom
                push_i16(body, high[0]); // right
                push_i16(body, low[1]); // top
                push_i16(body, low[0]); // left
            });
        }

        self.emit_draw(draw, &layout);

        if opened && !self.restore_dc() {
            self.note(LOSS_STATE, "a clip scope could not be closed");
        }
    }

    /// Maps a stored-space rectangle (left, top, right, bottom) through the
    /// canonical canvas transform into a logical clip rectangle.
    fn clip_rect_logical(&mut self, bounds: (f64, f64, f64, f64)) -> Option<([i16; 2], [i16; 2])> {
        let (left, top, right, bottom) = bounds;
        if !(left.is_finite() && top.is_finite() && right.is_finite() && bottom.is_finite()) {
            self.note(LOSS_CLIP, "a non-finite clip rectangle was ignored");
            return None;
        }
        let layout = Layout {
            effective_scale: self.canvas_scale,
            origin: (0.0, 0.0),
            world: Matrix::identity(),
            group: self.transform,
            preamble: self.preamble,
            fit: self.fit,
            k: self.k,
            vp_org: self.vp_org,
        };
        let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
        if !layout.axis_aligned() {
            self.note(
                LOSS_CLIP,
                "a rotated clip rectangle was replaced by its axis-aligned bounds",
            );
        }
        let mut low = [i16::MAX, i16::MAX];
        let mut high = [i16::MIN, i16::MIN];
        let mut clamped = false;
        for corner in corners {
            let out = layout.out_point(corner.0, corner.1);
            let (point, was_clamped) = layout.logical_of_out(out);
            clamped |= was_clamped;
            low[0] = low[0].min(point[0]);
            low[1] = low[1].min(point[1]);
            high[0] = high[0].max(point[0]);
            high[1] = high[1].max(point[1]);
        }
        if clamped {
            self.note(
                LOSS_COORDINATE,
                "a clip coordinate outside the 16-bit range was clamped",
            );
        }
        Some((low, high))
    }

    fn emit_intersect_clip(&mut self, rect: DeviceRect) {
        let bounds = (
            rect.left as f64,
            rect.top as f64,
            rect.right as f64,
            rect.bottom as f64,
        );
        if let Some((low, high)) = self.clip_rect_logical(bounds) {
            self.record(META_INTERSECTCLIPRECT, |body| {
                push_i16(body, high[1]);
                push_i16(body, high[0]);
                push_i16(body, low[1]);
                push_i16(body, low[0]);
            });
        }
    }

    // --- pattern definitions ----------------------------------------------

    /// Creates the DIB pattern brush for a raster pattern definition when the
    /// raster can be decoded. With `quiet`, failures are left for the fill
    /// that references the pattern to report.
    fn try_create_pattern_brush(&mut self, def: &RasterPatternDef, quiet: bool) -> bool {
        let (width, height, rgba) = match decode_png_raster(&def.raster) {
            Ok(decoded) => decoded,
            Err(detail) => {
                if !quiet {
                    self.note(LOSS_PATTERN, detail);
                }
                return false;
            }
        };
        let Some((dib, translucent)) = rgb24_dib(width, height, &rgba) else {
            if !quiet {
                self.note(LOSS_PATTERN, "the pattern raster is too large for a DIB");
            }
            return false;
        };
        if translucent {
            self.note(
                LOSS_OPACITY,
                "a translucent pattern brush was composited over white",
            );
        }
        let Some(slot) = self.alloc() else {
            self.note(
                LOSS_OBJECTS,
                "the WMF object table is full; the pattern brush could not be created",
            );
            return false;
        };
        self.record(META_DIBCREATEPATTERNBRUSH, |body| {
            push_u16(body, 3); // BS_DIBPATTERNPT
            push_u16(body, 0); // DIB_RGB_COLORS
            body.extend_from_slice(&dib);
        });
        self.pattern_slots.insert(def.id, slot);
        true
    }

    fn ensure_pattern_brush(&mut self, id: u32) -> bool {
        if self.pattern_slots.contains_key(&id) {
            return true;
        }
        let Some(def) = self.raster_patterns.get(&id).cloned() else {
            return false;
        };
        self.try_create_pattern_brush(&def, true)
    }

    // --- paint resolution --------------------------------------------------

    fn resolve_paint(&mut self, draw: &Draw, effective_scale: f64) -> PaintSpec {
        let model = &draw.paint;
        if model.fill.is_some() || model.stroke.is_some() || model.stroke_from_fill {
            if model.opacity != 1.0 {
                self.note(
                    LOSS_OPACITY,
                    format!(
                        "run opacity {} is not carried; the run is painted opaque",
                        model.opacity
                    ),
                );
            }
            let fill = self.resolve_fill(model.fill.as_ref());
            let fill_color = match &fill {
                Some(FillSpec::Solid(color)) => Some(*color),
                _ => None,
            };
            let stroke =
                self.resolve_stroke(model.stroke.as_ref(), model.stroke_from_fill, fill_color);
            return PaintSpec { fill, stroke };
        }
        if let Some(device) = &draw.device_paint {
            return self.resolve_device_paint(device, effective_scale);
        }
        PaintSpec::default()
    }

    fn resolve_fill(&mut self, fill: Option<&Fill>) -> Option<FillSpec> {
        let fill = fill?;
        if fill.opacity != 1.0 {
            self.note(
                LOSS_OPACITY,
                format!(
                    "fill opacity {} is not carried; the fill is painted opaque",
                    fill.opacity
                ),
            );
        }
        match &fill.style {
            FillStyle::None => None,
            FillStyle::Solid { color } => Some(FillSpec::Solid(*color)),
            FillStyle::PatternRef { id } => match pattern_id_from_ref(id) {
                Some(pattern) if self.raster_patterns.contains_key(&pattern) => {
                    Some(FillSpec::Pattern(pattern))
                }
                _ => {
                    self.note(
                        LOSS_PATTERN,
                        format!("pattern fill reference {id} has no raster pattern definition"),
                    );
                    None
                }
            },
            FillStyle::HatchRef { id } => match self.hatch_patterns.get(id).cloned() {
                Some(def) => Some(FillSpec::Hatch(def)),
                None => {
                    self.note(
                        LOSS_PATTERN,
                        format!("hatch fill reference {id} has no hatch pattern definition"),
                    );
                    None
                }
            },
            FillStyle::Gradient(_) => {
                self.note(
                    LOSS_FILL,
                    "a gradient fill cannot be carried by WMF; the shape is left unfilled",
                );
                None
            }
        }
    }

    fn resolve_stroke(
        &mut self,
        stroke: Option<&Stroke>,
        stroke_from_fill: bool,
        fill_color: Option<Color>,
    ) -> Option<StrokeSpec> {
        match stroke {
            None => {
                if stroke_from_fill {
                    let color = fill_color?;
                    Some(self.solid_stroke(color, 1.0))
                } else {
                    None
                }
            }
            Some(Stroke::NoneWithZeroWidth) => None,
            Some(Stroke::FromFill { color }) => Some(self.solid_stroke(*color, 1.0)),
            Some(Stroke::Solid {
                color,
                width,
                dash,
                cap,
                join,
                opacity,
            }) => {
                if *opacity != 1.0 {
                    self.note(
                        LOSS_OPACITY,
                        format!(
                            "stroke opacity {} is not carried; the stroke is painted opaque",
                            opacity
                        ),
                    );
                }
                let width_out = width_value(*width);
                if !width_out.is_finite() {
                    self.note(
                        LOSS_STROKE,
                        format!("a non-finite stroke width {width_out} dropped the stroke"),
                    );
                    return None;
                }
                if width_out <= 0.0 {
                    return None;
                }
                let cap_bits = match cap {
                    Some(LineCap::Square) => 0x0100,
                    Some(LineCap::Butt) => 0x0200,
                    _ => 0,
                };
                let join_bits = match join {
                    Some(LineJoin::Bevel) => 0x1000,
                    Some(LineJoin::Miter { limit }) => {
                        self.check_miter(*limit);
                        0x2000
                    }
                    _ => 0,
                };
                let width_logical = self.logical_width(width_out);
                let dash = self.resolve_dash(dash.as_ref(), width_logical);
                Some(StrokeSpec {
                    color: *color,
                    width_logical,
                    style_bits: cap_bits | join_bits,
                    dash,
                })
            }
        }
    }

    fn check_miter(&mut self, limit: f64) {
        if !limit.is_finite() || (limit - 10.0).abs() > 1e-6 {
            self.note(
                LOSS_STROKE,
                format!("a miter limit {limit} cannot be carried; WMF pens join at 10"),
            );
        }
    }

    fn solid_stroke(&mut self, color: Color, width_out: f64) -> StrokeSpec {
        let width_logical = self.logical_width(width_out);
        StrokeSpec {
            color,
            width_logical,
            style_bits: 0,
            dash: DashChoice::Solid,
        }
    }

    fn logical_width(&mut self, width_out: f64) -> i16 {
        let value = (width_out * self.fit * self.k).round();
        if !value.is_finite() || value < 1.0 {
            1
        } else if value > MAX_I16 {
            self.note(
                LOSS_STROKE,
                "a stroke width above the 16-bit range was clamped",
            );
            i16::MAX
        } else {
            value as i16
        }
    }

    fn resolve_dash(&mut self, dash: Option<&eikogram::Dash>, width_logical: i16) -> DashChoice {
        let Some(dash) = dash else {
            return DashChoice::Solid;
        };
        let entries = &dash.0;
        if entries.is_empty() {
            return DashChoice::Solid;
        }
        if entries
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            self.note(LOSS_DASH, "an invalid dash pattern was drawn solid");
            return DashChoice::Solid;
        }
        if !entries.iter().any(|value| *value > 0.0) {
            return DashChoice::Solid;
        }
        // Repeat an odd count to an even one, as SVG dashes do.
        let mut pattern = entries.clone();
        if pattern.len() % 2 == 1 {
            pattern.extend_from_slice(entries);
        }
        // The built-in WMF pen styles, in the output units the playback
        // returns: a multiple of the pen width (logical width / k).
        let unit = f64::from(width_logical) / self.k;
        let tolerance = 3.0 / self.k + 1e-9;
        let scaled: Vec<f64> = pattern.iter().map(|value| value * self.fit).collect();
        let candidates: [(u16, [f64; 6]); 4] = [
            (1, [5.0, 5.0, 5.0, 5.0, 5.0, 5.0]),
            (2, [1.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
            (3, [5.0, 5.0, 1.0, 5.0, 1.0, 1.0]),
            (4, [5.0, 5.0, 1.0, 1.0, 1.0, 5.0]),
        ];
        for (kind, multipliers) in candidates {
            let expected_len = match kind {
                1 | 2 => 2,
                3 => 4,
                _ => 6,
            };
            if scaled.len() == expected_len
                && scaled
                    .iter()
                    .zip(multipliers.iter())
                    .all(|(value, multiple)| (*value - multiple * unit).abs() <= tolerance)
            {
                return DashChoice::PenKind(kind);
            }
        }
        DashChoice::Custom(pattern)
    }

    fn resolve_device_paint(&mut self, device: &DevicePaint, effective_scale: f64) -> PaintSpec {
        let fill = match &device.brush {
            Some(DeviceBrush::Solid { style, color }) => match style {
                0 => Some(FillSpec::Solid(*color)),
                1 => None,
                other => {
                    self.note(
                        LOSS_PATTERN,
                        format!("a device brush style {other} is not carried; the fill is dropped"),
                    );
                    None
                }
            },
            Some(DeviceBrush::Pattern { id }) => match pattern_id_from_ref(id) {
                Some(pattern) if self.raster_patterns.contains_key(&pattern) => {
                    Some(FillSpec::Pattern(pattern))
                }
                _ => {
                    self.note(
                        LOSS_PATTERN,
                        format!("device pattern brush {id} has no raster pattern definition"),
                    );
                    None
                }
            },
            None => None,
        };
        let stroke = match &device.pen {
            Some(pen) => {
                let kind = pen.style & 0x000f;
                if kind == 5 {
                    None
                } else {
                    let style_bits = (pen.style & 0xff00) as u16;
                    if style_bits & 0xf000 == 0x2000 {
                        if let Some(limit) = device.miter_limit {
                            self.check_miter(f64::from(limit));
                        }
                    }
                    let width_out = if pen.width.x > 0 {
                        pen.width.x as f64 / effective_scale
                    } else {
                        1.0 / effective_scale
                    };
                    let width_out = if width_out.is_finite() && width_out > 0.0 {
                        width_out
                    } else {
                        1.0
                    };
                    let width_logical = self.logical_width(width_out);
                    let dash = match kind {
                        1..=4 => DashChoice::PenKind(kind as u16),
                        _ => DashChoice::Solid,
                    };
                    Some(StrokeSpec {
                        color: pen.color,
                        width_logical,
                        style_bits,
                        dash,
                    })
                }
            }
            None => None,
        };
        PaintSpec { fill, stroke }
    }

    fn pen_key(&self, stroke: &StrokeSpec) -> PenKey {
        let kind = match stroke.dash {
            DashChoice::PenKind(kind) => kind,
            _ => 0,
        };
        PenKey {
            style: kind | stroke.style_bits,
            width: stroke.width_logical,
            color: colorref(stroke.color),
        }
    }

    /// The stroke a shape record can carry: a custom dash pattern has no
    /// shape-outline form and is drawn solid.
    fn shape_stroke(&mut self, paint: &PaintSpec) -> Option<StrokeSpec> {
        let stroke = paint.stroke.clone()?;
        if matches!(stroke.dash, DashChoice::Custom(_)) {
            self.note(
                LOSS_DASH,
                "a custom dash pattern cannot be carried on a WMF shape outline; drawn solid",
            );
            Some(StrokeSpec {
                dash: DashChoice::Solid,
                ..stroke
            })
        } else {
            Some(stroke)
        }
    }

    fn select_brush_for(&mut self, fill: Option<&FillSpec>) -> bool {
        match fill {
            None => {
                self.select_brush(STOCK_NULL_BRUSH);
                true
            }
            Some(FillSpec::Solid(color)) => self.use_brush(BrushKey {
                style: 0,
                color: colorref(*color),
                hatch: 0,
            }),
            Some(FillSpec::Hatch(def)) => {
                if let Some(background) = def.background {
                    let value = colorref(background);
                    if self.dc.bk_color != value {
                        self.record(META_SETBKCOLOR, |body| push_u32(body, value));
                        self.dc.bk_color = value;
                    }
                    if self.dc.bk_mode != OPAQUE {
                        self.record(META_SETBKMODE, |body| push_u16(body, OPAQUE));
                        self.dc.bk_mode = OPAQUE;
                    }
                } else if self.dc.bk_mode != TRANSPARENT {
                    self.record(META_SETBKMODE, |body| push_u16(body, TRANSPARENT));
                    self.dc.bk_mode = TRANSPARENT;
                }
                self.use_brush(BrushKey {
                    style: 2,
                    color: colorref(def.foreground),
                    hatch: hatch_index(def.style),
                })
            }
            Some(FillSpec::Pattern(id)) => {
                if self.ensure_pattern_brush(*id) {
                    if let Some(slot) = self.pattern_slots.get(id).copied() {
                        self.select_brush(slot);
                        return true;
                    }
                }
                self.note(
                    LOSS_PATTERN,
                    format!("raster pattern {id} has no decodable brush; the fill is dropped"),
                );
                self.select_brush(STOCK_NULL_BRUSH);
                true
            }
        }
    }

    fn select_pen_for(&mut self, stroke: Option<&StrokeSpec>) -> bool {
        match stroke {
            None => {
                self.select_pen(STOCK_NULL_PEN);
                true
            }
            Some(stroke) => {
                let key = self.pen_key(stroke);
                self.use_pen(key)
            }
        }
    }

    // --- draw bodies -------------------------------------------------------

    fn emit_draw(&mut self, draw: &Draw, layout: &Layout) {
        let paint = self.resolve_paint(draw, layout.effective_scale);
        match &draw.body {
            DrawBody::Shape(shape) => self.emit_shape(shape.kind, &paint, layout),
            DrawBody::Path(path) => self.emit_path(path, &paint, layout),
            DrawBody::Text(text) => self.emit_text(text, layout),
            DrawBody::Image(image) => self.emit_image(image, draw, layout),
            DrawBody::BareRect(rect) => self.emit_bare_rect(rect, layout),
        }
    }

    fn emit_shape(&mut self, kind: ShapeKind, paint: &PaintSpec, layout: &Layout) {
        if paint.fill.is_none() && paint.stroke.is_none() {
            self.note(LOSS_PAINT, "a shape with no paint was dropped");
            return;
        }
        match kind {
            ShapeKind::Rect {
                x,
                y,
                width,
                height,
            } => {
                if !finite4(x, y, width, height) {
                    self.note(LOSS_COORDINATE, "a non-finite rectangle was dropped");
                    return;
                }
                if layout.axis_aligned() {
                    let corners = [
                        layout.out_point(x, y),
                        layout.out_point(x + width, y),
                        layout.out_point(x + width, y + height),
                        layout.out_point(x, y + height),
                    ];
                    if let Some((low, high)) = self.logical_box_with(&corners, layout) {
                        self.emit_rect(low, high, paint);
                    }
                } else {
                    let points = vec![
                        layout.out_point(x, y),
                        layout.out_point(x + width, y),
                        layout.out_point(x + width, y + height),
                        layout.out_point(x, y + height),
                    ];
                    self.emit_area_contours(
                        &[Contour {
                            points,
                            closed: true,
                        }],
                        paint,
                        layout,
                    );
                }
            }
            ShapeKind::RoundedRect {
                x,
                y,
                width,
                height,
                rx,
                ry,
            } => {
                if !finite4(x, y, width, height) || !finite4(rx, ry, 0.0, 0.0) {
                    self.note(
                        LOSS_COORDINATE,
                        "a non-finite rounded rectangle was dropped",
                    );
                    return;
                }
                if layout.axis_aligned() {
                    let corners = [
                        layout.out_point(x, y),
                        layout.out_point(x + width, y),
                        layout.out_point(x + width, y + height),
                        layout.out_point(x, y + height),
                    ];
                    if let Some((low, high)) = self.logical_box_with(&corners, layout) {
                        let linear = layout.linear();
                        let rx_out = rx.abs() / layout.effective_scale * linear.m11.abs();
                        let ry_out = ry.abs() / layout.effective_scale * linear.m22.abs();
                        let ellipse_width = layout.logical_dim(2.0 * rx_out);
                        let ellipse_height = layout.logical_dim(2.0 * ry_out);
                        self.emit_round_rect((ellipse_width, ellipse_height), low, high, paint);
                    }
                } else {
                    let points = rounded_rect_points(layout, x, y, width, height, rx, ry);
                    self.emit_area_contours(
                        &[Contour {
                            points,
                            closed: true,
                        }],
                        paint,
                        layout,
                    );
                }
            }
            ShapeKind::Ellipse { cx, cy, rx, ry } => {
                if !finite4(cx, cy, rx, ry) {
                    self.note(LOSS_COORDINATE, "a non-finite ellipse was dropped");
                    return;
                }
                let rx = rx.abs();
                let ry = ry.abs();
                if rx <= 0.0 || ry <= 0.0 {
                    self.note(LOSS_PATH, "a degenerate ellipse was dropped");
                    return;
                }
                if layout.axis_aligned() {
                    let linear = layout.linear();
                    let rx_out = rx / layout.effective_scale * linear.m11.abs();
                    let ry_out = ry / layout.effective_scale * linear.m22.abs();
                    if layout.dim_clamped(rx_out) || layout.dim_clamped(ry_out) {
                        self.note(
                            LOSS_COORDINATE,
                            "an ellipse radius outside the 16-bit range was clamped",
                        );
                    }
                    let rx_logical = i32::from(layout.logical_dim(rx_out));
                    let ry_logical = i32::from(layout.logical_dim(ry_out));
                    let center_out = layout.out_point(cx, cy);
                    let (center, clamped) = layout.logical_of_out(center_out);
                    if clamped {
                        self.note(
                            LOSS_COORDINATE,
                            "an ellipse center outside the 16-bit range was clamped",
                        );
                    }
                    let left = (i32::from(center[0]) - rx_logical).clamp(-32768, 32767) as i16;
                    let right = (i32::from(center[0]) + rx_logical).clamp(-32768, 32767) as i16;
                    let top = (i32::from(center[1]) - ry_logical).clamp(-32768, 32767) as i16;
                    let bottom = (i32::from(center[1]) + ry_logical).clamp(-32768, 32767) as i16;
                    self.emit_ellipse([left, top], [right, bottom], paint);
                } else {
                    let points = ellipse_points(layout, cx, cy, rx, ry);
                    self.emit_area_contours(
                        &[Contour {
                            points,
                            closed: true,
                        }],
                        paint,
                        layout,
                    );
                }
            }
        }
    }

    fn emit_rect(&mut self, low: [i16; 2], high: [i16; 2], paint: &PaintSpec) {
        let stroke = self.shape_stroke(paint);
        if !self.select_brush_for(paint.fill.as_ref()) || !self.select_pen_for(stroke.as_ref()) {
            return;
        }
        self.record(META_RECTANGLE, |body| {
            push_i16(body, high[1]);
            push_i16(body, high[0]);
            push_i16(body, low[1]);
            push_i16(body, low[0]);
        });
    }

    fn emit_ellipse(&mut self, low: [i16; 2], high: [i16; 2], paint: &PaintSpec) {
        let stroke = self.shape_stroke(paint);
        if !self.select_brush_for(paint.fill.as_ref()) || !self.select_pen_for(stroke.as_ref()) {
            return;
        }
        self.record(META_ELLIPSE, |body| {
            push_i16(body, high[1]);
            push_i16(body, high[0]);
            push_i16(body, low[1]);
            push_i16(body, low[0]);
        });
    }

    fn emit_round_rect(
        &mut self,
        corner: (i16, i16),
        low: [i16; 2],
        high: [i16; 2],
        paint: &PaintSpec,
    ) {
        let stroke = self.shape_stroke(paint);
        if !self.select_brush_for(paint.fill.as_ref()) || !self.select_pen_for(stroke.as_ref()) {
            return;
        }
        self.record(META_ROUNDRECT, |body| {
            push_i16(body, corner.1);
            push_i16(body, corner.0);
            push_i16(body, high[1]);
            push_i16(body, high[0]);
            push_i16(body, low[1]);
            push_i16(body, low[0]);
        });
    }

    // --- paths -------------------------------------------------------------

    fn emit_path(&mut self, path: &PathDraw, paint: &PaintSpec, layout: &Layout) {
        if paint.fill.is_none() && paint.stroke.is_none() {
            self.note(LOSS_PAINT, "a path with no paint was dropped");
            return;
        }
        if path.geometry.segments.is_empty() {
            if let Some(PathProgram::Circular(arc)) = &path.program {
                if self.emit_circular_arc(arc, paint, layout) {
                    return;
                }
            }
            self.note(LOSS_PATH, "a path with no geometry was dropped");
            return;
        }
        if self.try_emit_native_arc(&path.geometry, paint, layout) {
            return;
        }
        let contours = self.flatten_geometry(&path.geometry, layout);
        if contours.is_empty() {
            self.note(LOSS_PATH, "a path with no drawable geometry was dropped");
            return;
        }
        if matches!(
            paint.stroke.as_ref().map(|stroke| &stroke.dash),
            Some(DashChoice::Custom(_))
        ) {
            self.emit_dashed_path(&contours, paint, layout);
            return;
        }
        let fill_present = paint.fill.is_some();
        let stroke_present = paint.stroke.is_some();
        if fill_present && stroke_present {
            if contours.iter().any(|contour| !contour.closed) {
                // An open contour's fill closes implicitly while its WMF
                // polygon outline would also stroke the closing edge: emit
                // the fill and the stroke as separate records.
                let fill_only = PaintSpec {
                    fill: paint.fill.clone(),
                    stroke: None,
                };
                self.emit_area_contours(&contours, &fill_only, layout);
                if let Some(stroke) = paint.stroke.clone() {
                    self.emit_stroke_contours(&contours, &stroke, layout);
                }
            } else {
                self.emit_area_contours(&contours, paint, layout);
            }
        } else if fill_present {
            self.emit_area_contours(&contours, paint, layout);
        } else if let Some(stroke) = paint.stroke.clone() {
            self.emit_stroke_contours(&contours, &stroke, layout);
        }
    }

    fn emit_stroke_contours(&mut self, contours: &[Contour], stroke: &StrokeSpec, layout: &Layout) {
        if contours.iter().all(|contour| contour.closed) {
            let paint = PaintSpec {
                fill: None,
                stroke: Some(stroke.clone()),
            };
            self.emit_area_contours(contours, &paint, layout);
            return;
        }
        if !self.select_brush_for(None) {
            return;
        }
        if !self.select_pen_for(Some(stroke)) {
            return;
        }
        for contour in contours {
            let logical = self.logical_points(&contour.points, layout);
            if contour.closed {
                let mut points = logical;
                if points.len() >= 2 && points.first() == points.last() {
                    points.pop();
                }
                if points.len() >= 2 {
                    self.emit_polygon_record(&points);
                }
            } else if logical.len() >= 2 {
                self.emit_polyline_record(&logical);
            }
        }
    }

    fn emit_dashed_path(&mut self, contours: &[Contour], paint: &PaintSpec, layout: &Layout) {
        let Some(stroke) = paint.stroke.clone() else {
            return;
        };
        let DashChoice::Custom(pattern) = &stroke.dash else {
            return;
        };
        let pattern = pattern.clone();
        let solid = StrokeSpec {
            dash: DashChoice::Solid,
            ..stroke
        };
        if paint.fill.is_some() {
            let fill_only = PaintSpec {
                fill: paint.fill.clone(),
                stroke: None,
            };
            self.emit_area_contours(contours, &fill_only, layout);
        }
        if !self.select_brush_for(None) {
            return;
        }
        if !self.select_pen_for(Some(&solid)) {
            return;
        }
        let mut cut_any = false;
        let mut overflowed = false;
        for contour in contours {
            let mut points = contour.points.clone();
            if contour.closed {
                if let Some(first) = points.first().copied() {
                    points.push(first);
                }
            }
            match dash_polyline(&points, &pattern) {
                Some(dashes) => {
                    if !dashes.is_empty() {
                        cut_any = true;
                    }
                    for dash in dashes {
                        let logical = self.logical_points(&dash, layout);
                        if logical.len() >= 2 {
                            self.emit_polyline_record(&logical);
                        }
                    }
                }
                None => {
                    overflowed = true;
                    let logical = self.logical_points(&points, layout);
                    if logical.len() >= 2 {
                        self.emit_polyline_record(&logical);
                    }
                }
            }
        }
        if overflowed {
            self.note(
                LOSS_DASH,
                "a dash pattern was too dense to cut; the stroke was drawn solid",
            );
        } else if cut_any || !contours.is_empty() {
            self.note(
                LOSS_DASH,
                "a custom dash pattern was cut into separate stroked segments",
            );
        }
    }

    fn logical_points(&mut self, points: &[(f64, f64)], layout: &Layout) -> Vec<[i16; 2]> {
        let mut source: Vec<(f64, f64)> = points.to_vec();
        if source.len() > MAX_CONTOUR_POINTS {
            let step = source.len().div_ceil(MAX_CONTOUR_POINTS - 1);
            let last = source.last().copied();
            let mut thinned: Vec<(f64, f64)> = source.iter().step_by(step).copied().collect();
            if let Some(last) = last {
                thinned.push(last);
            }
            source = thinned;
            self.note(
                LOSS_PATH,
                "a contour exceeded 32,767 points and was thinned",
            );
        }
        let mut out: Vec<[i16; 2]> = Vec::with_capacity(source.len());
        let mut clamped = false;
        for point in source {
            if !point.0.is_finite() || !point.1.is_finite() {
                continue;
            }
            let (logical, was_clamped) = layout.logical_of_out(point);
            clamped |= was_clamped;
            if out.last() != Some(&logical) {
                out.push(logical);
            }
        }
        if clamped {
            self.note(
                LOSS_COORDINATE,
                "a path coordinate outside the 16-bit range was clamped",
            );
        }
        out
    }

    fn emit_polygon_record(&mut self, points: &[[i16; 2]]) {
        self.record(META_POLYGON, |body| {
            push_u16(body, points.len() as u16);
            for point in points {
                push_i16(body, point[0]);
                push_i16(body, point[1]);
            }
        });
    }

    fn emit_polyline_record(&mut self, points: &[[i16; 2]]) {
        self.record(META_POLYLINE, |body| {
            push_u16(body, points.len() as u16);
            for point in points {
                push_i16(body, point[0]);
                push_i16(body, point[1]);
            }
        });
    }

    fn emit_poly_polygon_record(&mut self, polygons: &[Vec<[i16; 2]>]) {
        self.record(META_POLYPOLYGON, |body| {
            push_u16(body, polygons.len() as u16);
            for polygon in polygons {
                push_u16(body, polygon.len() as u16);
            }
            for polygon in polygons {
                for point in polygon {
                    push_i16(body, point[0]);
                    push_i16(body, point[1]);
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Free helpers
// ---------------------------------------------------------------------------

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_i16(out: &mut Vec<u8>, value: i16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn colorref(color: Color) -> u32 {
    u32::from(color.red) | (u32::from(color.green) << 8) | (u32::from(color.blue) << 16)
}

fn placeable_checksum(header: &[u8]) -> u16 {
    header.chunks_exact(2).take(10).fold(0u16, |acc, pair| {
        acc ^ u16::from_le_bytes([pair[0], pair[1]])
    })
}

fn width_value(width: Width) -> f64 {
    match width {
        Width::OnePixel | Width::OneLegacy => 1.0,
        Width::Scaled(value) => value,
        Width::Count(value) => value as f64,
        Width::Zero => 0.0,
    }
}

fn hatch_index(style: HatchStyle) -> u16 {
    match style {
        HatchStyle::Horizontal => 0,
        HatchStyle::Vertical => 1,
        HatchStyle::ForwardDiagonal => 2,
        HatchStyle::BackDiagonal => 3,
        HatchStyle::Cross => 4,
        HatchStyle::DiagonalCross => 5,
    }
}

fn finite4(a: f64, b: f64, c: f64, d: f64) -> bool {
    a.is_finite() && b.is_finite() && c.is_finite() && d.is_finite()
}

fn intersect_boxes(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3))
}

/// The reference bounding box of a clip path in stored coordinates.
fn geometry_bounds(geometry: &PathGeometry) -> Option<(f64, f64, f64, f64)> {
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    let mut include = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            bounds = Some(match bounds {
                Some((left, top, right, bottom)) => {
                    (left.min(x), top.min(y), right.max(x), bottom.max(y))
                }
                None => (x, y, x, y),
            });
        }
    };
    for segment in &geometry.segments {
        match *segment {
            Segment::MoveTo { x, y } | Segment::LineTo { x, y } => include(x, y),
            Segment::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                include(x1, y1);
                include(x2, y2);
                include(x, y);
            }
            Segment::ArcTo { x, y, .. } => include(x, y),
            Segment::Close => {}
        }
    }
    bounds
}

fn pattern_id_from_ref(id: &str) -> Option<u32> {
    let trimmed = id.strip_prefix("img-").unwrap_or(id);
    let trimmed = trimmed.strip_suffix("-ref").unwrap_or(trimmed);
    trimmed.parse::<u32>().ok()
}

/// Decodes a raster payload into RGBA, refusing JPEG payloads (no decoder in
/// this crate) and rasters outside the 16-bit WMF bitmap limits.
fn decode_png_raster(raster: &Raster) -> Result<(u32, u32, Vec<u8>), String> {
    match &raster.format {
        RasterFormat::Png => {
            let (width, height) = super::lower_raster::png_dims(&raster.payload)?;
            if width == 0 || height == 0 {
                return Err("a zero-sized raster payload cannot be lowered".to_string());
            }
            if width > 32767 || height > 32767 {
                return Err(format!(
                    "raster dimensions {width} x {height} exceed the 16-bit WMF bitmap limit"
                ));
            }
            let pixels = u64::from(width) * u64::from(height);
            if pixels > MAX_IMAGE_PIXELS {
                return Err(format!(
                    "raster pixel count {pixels} exceeds the {MAX_IMAGE_PIXELS} limit"
                ));
            }
            super::lower_raster::decode_png_rgba(&raster.payload)
        }
        RasterFormat::Jpeg { .. } => {
            Err("a JPEG raster payload has no DIB decoder in this crate".to_string())
        }
    }
}

/// A bottom-up 24-bit BI_RGB DIB of straight-alpha RGBA composited over
/// white, with a flag reporting whether any pixel was translucent.
fn rgb24_dib(width: u32, height: u32, rgba: &[u8]) -> Option<(Vec<u8>, bool)> {
    let width_usize = usize::try_from(width).ok()?;
    let height_usize = usize::try_from(height).ok()?;
    if width_usize == 0 || height_usize == 0 {
        return None;
    }
    let needed = width_usize.checked_mul(height_usize)?.checked_mul(4)?;
    if rgba.len() < needed {
        return None;
    }
    let row_bits = width_usize.checked_mul(24)?;
    let row_stride = row_bits.checked_add(31)? / 32 * 4;
    let image_size = row_stride.checked_mul(height_usize)?;
    let image_size_u32 = u32::try_from(image_size).ok()?;
    let mut out = Vec::with_capacity(40 + image_size);
    push_u32(&mut out, 40);
    push_u32(&mut out, width);
    push_u32(&mut out, height);
    push_u16(&mut out, 1);
    push_u16(&mut out, 24);
    push_u32(&mut out, 0); // BI_RGB
    push_u32(&mut out, image_size_u32);
    push_u32(&mut out, 2835);
    push_u32(&mut out, 2835);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    let mut bits = vec![0u8; image_size];
    let mut translucent = false;
    let over = |channel: u8, alpha: u32| -> u8 {
        ((u32::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
    };
    for row in 0..height_usize {
        let source_row = row * width_usize * 4;
        let target_row = (height_usize - 1 - row) * row_stride;
        for column in 0..width_usize {
            let source = source_row + column * 4;
            let pixel = &rgba[source..source + 4];
            let alpha = u32::from(pixel[3]);
            if alpha != 255 {
                translucent = true;
            }
            let target = target_row + column * 3;
            bits[target] = over(pixel[2], alpha);
            bits[target + 1] = over(pixel[1], alpha);
            bits[target + 2] = over(pixel[0], alpha);
        }
    }
    out.extend_from_slice(&bits);
    Some((out, translucent))
}

fn encode_cp1252(text: &str) -> (Vec<u8>, bool) {
    const HIGH: [Option<char>; 32] = [
        Some('€'),
        None,
        Some('‚'),
        Some('ƒ'),
        Some('„'),
        Some('…'),
        Some('†'),
        Some('‡'),
        Some('ˆ'),
        Some('‰'),
        Some('Š'),
        Some('‹'),
        Some('Œ'),
        None,
        Some('Ž'),
        None,
        None,
        Some('‘'),
        Some('’'),
        Some('“'),
        Some('”'),
        Some('•'),
        Some('–'),
        Some('—'),
        Some('˜'),
        Some('™'),
        Some('š'),
        Some('›'),
        Some('œ'),
        None,
        Some('ž'),
        Some('Ÿ'),
    ];
    let mut out = Vec::with_capacity(text.len());
    let mut loss = false;
    for ch in text.chars() {
        let code = ch as u32;
        if code < 0x80 || (0xA0..=0xFF).contains(&code) {
            out.push(code as u8);
            continue;
        }
        match HIGH.iter().position(|entry| *entry == Some(ch)) {
            Some(index) => out.push(0x80 + index as u8),
            None => {
                loss = true;
                out.push(b'?');
            }
        }
    }
    (out, loss)
}

// ---------------------------------------------------------------------------
// Geometry flattening
// ---------------------------------------------------------------------------

fn push_point(points: &mut Vec<(f64, f64)>, point: (f64, f64)) {
    if points.last() != Some(&point) {
        points.push(point);
    }
}

fn distance_to_line(point: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let length_squared = dx * dx + dy * dy;
    if length_squared <= 1e-24 {
        let ex = point.0 - a.0;
        let ey = point.1 - a.1;
        return (ex * ex + ey * ey).sqrt();
    }
    ((point.0 - a.0) * dy - (point.1 - a.1) * dx).abs() / length_squared.sqrt()
}

fn flatten_cubic(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    tolerance: f64,
    depth: u32,
    out: &mut Vec<(f64, f64)>,
) {
    if !(p0.0.is_finite()
        && p0.1.is_finite()
        && p1.0.is_finite()
        && p1.1.is_finite()
        && p2.0.is_finite()
        && p2.1.is_finite()
        && p3.0.is_finite()
        && p3.1.is_finite())
    {
        push_point(out, p3);
        return;
    }
    let flat = depth >= 12
        || (distance_to_line(p1, p0, p3) <= tolerance && distance_to_line(p2, p0, p3) <= tolerance);
    if flat {
        push_point(out, p3);
        return;
    }
    let mid = |a: (f64, f64), b: (f64, f64)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p23 = mid(p2, p3);
    let p012 = mid(p01, p12);
    let p123 = mid(p12, p23);
    let p0123 = mid(p012, p123);
    flatten_cubic(p0, p01, p012, p0123, tolerance, depth + 1, out);
    flatten_cubic(p0123, p123, p23, p3, tolerance, depth + 1, out);
}

struct ArcParams {
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    phi: f64,
    theta1: f64,
    delta: f64,
}

fn arc_parameters(
    start: (f64, f64),
    rx_in: f64,
    ry_in: f64,
    rotation_deg: f64,
    large: bool,
    sweep: bool,
    end: (f64, f64),
) -> Option<ArcParams> {
    if !finite4(start.0, start.1, end.0, end.1)
        || !rx_in.is_finite()
        || !ry_in.is_finite()
        || !rotation_deg.is_finite()
    {
        return None;
    }
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if rx == 0.0 || ry == 0.0 {
        return None;
    }
    if (start.0 - end.0).abs() < 1e-12 && (start.1 - end.1).abs() < 1e-12 {
        return None;
    }
    let phi = rotation_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx = (start.0 - end.0) / 2.0;
    let dy = (start.1 - end.1) / 2.0;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if !lambda.is_finite() {
        return None;
    }
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
    }
    let numerator = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let denominator = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    if denominator <= 0.0 || !denominator.is_finite() {
        return None;
    }
    let sign = if large != sweep { 1.0 } else { -1.0 };
    let coefficient = sign * (numerator.max(0.0) / denominator).sqrt();
    let cxp = coefficient * (rx * y1p / ry);
    let cyp = coefficient * (-ry * x1p / rx);
    let cx = cos_phi * cxp - sin_phi * cyp + (start.0 + end.0) / 2.0;
    let cy = sin_phi * cxp + cos_phi * cyp + (start.1 + end.1) / 2.0;
    if !cx.is_finite() || !cy.is_finite() {
        return None;
    }
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = uy.atan2(ux);
    let mut delta = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    if !delta.is_finite() {
        return None;
    }
    if !sweep && delta > 0.0 {
        delta -= 2.0 * std::f64::consts::PI;
    }
    if sweep && delta < 0.0 {
        delta += 2.0 * std::f64::consts::PI;
    }
    if delta == 0.0 {
        return None;
    }
    Some(ArcParams {
        cx,
        cy,
        rx,
        ry,
        phi,
        theta1,
        delta,
    })
}

/// Samples an elliptical arc (excluding the start, including the end) to
/// within `tolerance` in the arc's coordinate space.
#[allow(clippy::too_many_arguments)]
fn sample_arc(
    start: (f64, f64),
    rx: f64,
    ry: f64,
    rotation_deg: f64,
    large: bool,
    sweep: bool,
    end: (f64, f64),
    tolerance: f64,
) -> Vec<(f64, f64)> {
    let Some(params) = arc_parameters(start, rx, ry, rotation_deg, large, sweep, end) else {
        return Vec::new();
    };
    let (sin_phi, cos_phi) = params.phi.sin_cos();
    let radius_min = params.rx.min(params.ry);
    let tolerance = tolerance.max(1e-9);
    let step = if tolerance >= radius_min {
        0.5 * std::f64::consts::PI
    } else {
        2.0 * (1.0 - tolerance / radius_min).acos()
    };
    let step = step.clamp(1e-4, 0.5 * std::f64::consts::PI);
    let count = ((params.delta.abs() / step).ceil() as usize).clamp(1, 4096);
    let mut out = Vec::with_capacity(count);
    for index in 1..=count {
        if index == count {
            out.push(end);
            break;
        }
        let theta = params.theta1 + params.delta * (index as f64 / count as f64);
        let (sin_theta, cos_theta) = theta.sin_cos();
        let x = params.cx + params.rx * cos_theta * cos_phi - params.ry * sin_theta * sin_phi;
        let y = params.cy + params.rx * cos_theta * sin_phi + params.ry * sin_theta * cos_phi;
        out.push((x, y));
    }
    out
}

fn ellipse_points(layout: &Layout, cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<(f64, f64)> {
    let radius = rx.max(ry).max(1e-9);
    let tolerance = 0.05;
    let step = if tolerance >= radius {
        0.5 * std::f64::consts::PI
    } else {
        2.0 * (1.0 - tolerance / radius).acos()
    };
    let step = step.clamp(1e-3, 0.5 * std::f64::consts::PI);
    let count = ((2.0 * std::f64::consts::PI) / step).ceil() as usize;
    let count = count.clamp(8, 2048);
    let mut points = Vec::with_capacity(count);
    for index in 0..count {
        let theta = 2.0 * std::f64::consts::PI * (index as f64 / count as f64);
        let (sin_theta, cos_theta) = theta.sin_cos();
        let point = layout.norm(cx + rx * cos_theta, cy + ry * sin_theta);
        points.push(layout.out_from_norm(point));
    }
    points
}

fn rounded_rect_points(
    layout: &Layout,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rx: f64,
    ry: f64,
) -> Vec<(f64, f64)> {
    let rx = rx.abs().min(width.abs() / 2.0);
    let ry = ry.abs().min(height.abs() / 2.0);
    let left = x.min(x + width);
    let right = x.max(x + width);
    let top = y.min(y + height);
    let bottom = y.max(y + height);
    if rx <= 0.0 || ry <= 0.0 {
        return vec![
            layout.out_point(left, top),
            layout.out_point(right, top),
            layout.out_point(right, bottom),
            layout.out_point(left, bottom),
        ];
    }
    let steps = 8usize;
    let mut points = Vec::new();
    let mut push_arc = |cx: f64, cy: f64, start: f64| {
        for index in 0..=steps {
            let theta = start + (std::f64::consts::FRAC_PI_2) * (index as f64 / steps as f64);
            let (sin_theta, cos_theta) = theta.sin_cos();
            let point = layout.norm(cx + rx * cos_theta, cy + ry * sin_theta);
            push_point(&mut points, layout.out_from_norm(point));
        }
    };
    // Corners in clockwise order (y down): top-right, bottom-right,
    // bottom-left, top-left.
    push_arc(right - rx, top + ry, -std::f64::consts::FRAC_PI_2);
    push_arc(right - rx, bottom - ry, 0.0);
    push_arc(left + rx, bottom - ry, std::f64::consts::FRAC_PI_2);
    push_arc(left + rx, top + ry, std::f64::consts::PI);
    points
}

impl Writer {
    fn flatten_geometry(&mut self, geometry: &PathGeometry, layout: &Layout) -> Vec<Contour> {
        let tolerance = (FLATNESS_LOGICAL / (layout.k * layout.fit)).clamp(MIN_FLATNESS_OUT, 0.25);
        let arc_tolerance = tolerance / layout.linear_scale();
        let mut contours: Vec<Contour> = Vec::new();
        let mut current: Option<Contour> = None;
        let mut open = false;
        let mut current_norm = (0.0, 0.0);
        let mut start_norm = (0.0, 0.0);
        let mut last_out: Option<(f64, f64)> = None;
        let mut start_out: Option<(f64, f64)> = None;

        let flush = |current: &mut Option<Contour>, contours: &mut Vec<Contour>| {
            if let Some(contour) = current.take() {
                if !contour.points.is_empty() {
                    contours.push(contour);
                }
            }
        };

        for segment in &geometry.segments {
            match *segment {
                Segment::MoveTo { x, y } => {
                    if !x.is_finite() || !y.is_finite() {
                        self.note(LOSS_COORDINATE, "a non-finite move was dropped from a path");
                        flush(&mut current, &mut contours);
                        open = false;
                        last_out = None;
                        start_out = None;
                        continue;
                    }
                    flush(&mut current, &mut contours);
                    let norm = layout.norm(x, y);
                    let out = layout.out_from_norm(norm);
                    current = Some(Contour {
                        points: vec![out],
                        closed: false,
                    });
                    current_norm = norm;
                    start_norm = norm;
                    last_out = Some(out);
                    start_out = Some(out);
                    open = true;
                }
                Segment::LineTo { x, y } => {
                    if !x.is_finite() || !y.is_finite() {
                        self.note(
                            LOSS_COORDINATE,
                            "a non-finite line endpoint was dropped from a path",
                        );
                        flush(&mut current, &mut contours);
                        open = false;
                        current_norm = start_norm;
                        last_out = start_out;
                        continue;
                    }
                    let norm = layout.norm(x, y);
                    let out = layout.out_from_norm(norm);
                    if !open {
                        let anchor = last_out.unwrap_or(out);
                        current = Some(Contour {
                            points: vec![anchor],
                            closed: false,
                        });
                        start_out = Some(anchor);
                        open = true;
                    }
                    if let Some(contour) = current.as_mut() {
                        push_point(&mut contour.points, out);
                    }
                    current_norm = norm;
                    last_out = Some(out);
                }
                Segment::CubicTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => {
                    if !finite4(x1, y1, x2, y2) || !x.is_finite() || !y.is_finite() {
                        self.note(
                            LOSS_COORDINATE,
                            "a non-finite cubic control point was dropped from a path",
                        );
                        if x.is_finite() && y.is_finite() {
                            let out = layout.out_point(x, y);
                            if open {
                                if let Some(contour) = current.as_mut() {
                                    push_point(&mut contour.points, out);
                                }
                            }
                            current_norm = layout.norm(x, y);
                            last_out = Some(out);
                        } else {
                            flush(&mut current, &mut contours);
                            open = false;
                        }
                        continue;
                    }
                    let end_out = layout.out_point(x, y);
                    let p1 = layout.out_point(x1, y1);
                    let p2 = layout.out_point(x2, y2);
                    let p0 = match last_out {
                        Some(point) => point,
                        None => {
                            // A cubic without a current point starts where it
                            // ends; the contour is still anchored there.
                            if let Some(anchor) = start_out {
                                anchor
                            } else {
                                end_out
                            }
                        }
                    };
                    if !open {
                        current = Some(Contour {
                            points: vec![p0],
                            closed: false,
                        });
                        start_out = Some(p0);
                        open = true;
                    }
                    let mut points = vec![p0];
                    push_point(&mut points, p0);
                    let mut flattened = Vec::new();
                    flatten_cubic(p0, p1, p2, end_out, tolerance, 0, &mut flattened);
                    if let Some(contour) = current.as_mut() {
                        for point in flattened {
                            push_point(&mut contour.points, point);
                        }
                    }
                    current_norm = layout.norm(x, y);
                    last_out = Some(end_out);
                }
                Segment::ArcTo {
                    rx,
                    ry,
                    rotation,
                    large,
                    sweep,
                    x,
                    y,
                } => {
                    if !finite4(rx, ry, rotation, x) || !y.is_finite() {
                        self.note(LOSS_COORDINATE, "a non-finite arc was dropped from a path");
                        if x.is_finite() && y.is_finite() {
                            let out = layout.out_point(x, y);
                            if open {
                                if let Some(contour) = current.as_mut() {
                                    push_point(&mut contour.points, out);
                                }
                            }
                            current_norm = layout.norm(x, y);
                            last_out = Some(out);
                        }
                        continue;
                    }
                    let end_norm = layout.norm(x, y);
                    let start = current_norm;
                    let rx_norm = rx.abs() / layout.effective_scale;
                    let ry_norm = ry.abs() / layout.effective_scale;
                    let samples = sample_arc(
                        start,
                        rx_norm,
                        ry_norm,
                        rotation,
                        large,
                        sweep,
                        end_norm,
                        arc_tolerance,
                    );
                    if !open {
                        let anchor = layout.out_from_norm(start);
                        current = Some(Contour {
                            points: vec![anchor],
                            closed: false,
                        });
                        start_out = Some(anchor);
                        open = true;
                    }
                    if samples.is_empty() {
                        let out = layout.out_from_norm(end_norm);
                        if let Some(contour) = current.as_mut() {
                            push_point(&mut contour.points, out);
                        }
                    } else {
                        if let Some(contour) = current.as_mut() {
                            for sample in &samples {
                                let out = layout.out_from_norm(*sample);
                                push_point(&mut contour.points, out);
                            }
                        }
                    }
                    current_norm = end_norm;
                    last_out = Some(layout.out_from_norm(end_norm));
                }
                Segment::Close => {
                    if let Some(mut contour) = current.take() {
                        contour.closed = true;
                        if contour.points.len() >= 2 {
                            contours.push(contour);
                        }
                    }
                    open = false;
                    current_norm = start_norm;
                    last_out = start_out;
                }
            }
        }
        flush(&mut current, &mut contours);
        contours
    }

    fn emit_circular_arc(&mut self, arc: &ArcForm, paint: &PaintSpec, layout: &Layout) -> bool {
        if !layout.axis_aligned() {
            return false;
        }
        let box_corners = [
            (arc.arc_box.left as f64, arc.arc_box.top as f64),
            (arc.arc_box.right as f64, arc.arc_box.top as f64),
            (arc.arc_box.right as f64, arc.arc_box.bottom as f64),
            (arc.arc_box.left as f64, arc.arc_box.bottom as f64),
        ];
        if !box_corners
            .iter()
            .all(|(x, y)| x.is_finite() && y.is_finite())
        {
            return false;
        }
        let out_corners = [
            layout.out_point(box_corners[0].0, box_corners[0].1),
            layout.out_point(box_corners[1].0, box_corners[1].1),
            layout.out_point(box_corners[2].0, box_corners[2].1),
            layout.out_point(box_corners[3].0, box_corners[3].1),
        ];
        let Some((low, high)) = self.logical_box_with(&out_corners, layout) else {
            return false;
        };
        let (start, end) = if arc.clockwise {
            (arc.end, arc.start)
        } else {
            (arc.start, arc.end)
        };
        let start_out = layout.out_point(start.x as f64, start.y as f64);
        let end_out = layout.out_point(end.x as f64, end.y as f64);
        let (start_logical, start_clamped) = layout.logical_of_out(start_out);
        let (end_logical, end_clamped) = layout.logical_of_out(end_out);
        if start_clamped || end_clamped {
            self.note(
                LOSS_COORDINATE,
                "an arc radial outside the 16-bit range was clamped",
            );
        }
        match arc.kind {
            ArcKind::Arc => {
                if paint.fill.is_some() || paint.stroke.is_none() {
                    return false;
                }
                if !self.select_brush_for(None) {
                    return true;
                }
                if !self.select_pen_for(paint.stroke.as_ref()) {
                    return true;
                }
                self.record(META_ARC, |body| {
                    push_arc_body(body, low, high, start_logical, end_logical);
                });
            }
            ArcKind::Chord => {
                let stroke = self.shape_stroke(paint);
                if !self.select_brush_for(paint.fill.as_ref())
                    || !self.select_pen_for(stroke.as_ref())
                {
                    return true;
                }
                self.record(META_CHORD, |body| {
                    push_arc_body(body, low, high, start_logical, end_logical);
                });
            }
            ArcKind::Pie => {
                let stroke = self.shape_stroke(paint);
                if !self.select_brush_for(paint.fill.as_ref())
                    || !self.select_pen_for(stroke.as_ref())
                {
                    return true;
                }
                self.record(META_PIE, |body| {
                    push_arc_body(body, low, high, start_logical, end_logical);
                });
            }
        }
        true
    }

    fn try_emit_native_arc(
        &mut self,
        geometry: &PathGeometry,
        paint: &PaintSpec,
        layout: &Layout,
    ) -> bool {
        if !layout.axis_aligned() {
            return false;
        }
        let segments = &geometry.segments;
        let (start_x, start_y) = match segments.first() {
            Some(Segment::MoveTo { x, y }) => (*x, *y),
            _ => return false,
        };
        let (rx, ry, rotation, large, sweep, end_x, end_y) = match segments.get(1) {
            Some(Segment::ArcTo {
                rx,
                ry,
                rotation,
                large,
                sweep,
                x,
                y,
            }) => (*rx, *ry, *rotation, *large, *sweep, *x, *y),
            _ => return false,
        };
        if rotation.abs() > 1e-9
            || rx <= 0.0
            || ry <= 0.0
            || large
            || sweep
            || !finite4(start_x, start_y, rx, ry)
            || !finite4(rotation, end_x, end_y, 0.0)
        {
            return false;
        }
        let rest = &segments[2..];
        enum NativeKind {
            Arc,
            Chord,
            Pie(f64, f64),
        }
        let kind = match rest {
            [] => NativeKind::Arc,
            [Segment::Close] => NativeKind::Chord,
            [Segment::LineTo { x, y }, Segment::Close] => NativeKind::Pie(*x, *y),
            _ => return false,
        };
        let Some(params) = arc_parameters(
            (start_x, start_y),
            rx,
            ry,
            0.0,
            false,
            false,
            (end_x, end_y),
        ) else {
            return false;
        };
        if let NativeKind::Pie(px, py) = kind {
            let tolerance = 1e-3 * params.rx.max(params.ry).max(1.0);
            if (params.cx - px).abs() > tolerance || (params.cy - py).abs() > tolerance {
                return false;
            }
        }
        if let NativeKind::Arc = kind {
            if paint.fill.is_some() || paint.stroke.is_none() {
                return false;
            }
        }
        let corners = [
            (params.cx - params.rx, params.cy - params.ry),
            (params.cx + params.rx, params.cy - params.ry),
            (params.cx + params.rx, params.cy + params.ry),
            (params.cx - params.rx, params.cy + params.ry),
        ];
        let out_corners = [
            layout.out_point(corners[0].0, corners[0].1),
            layout.out_point(corners[1].0, corners[1].1),
            layout.out_point(corners[2].0, corners[2].1),
            layout.out_point(corners[3].0, corners[3].1),
        ];
        let Some((low, high)) = self.logical_box_with(&out_corners, layout) else {
            return false;
        };
        let start_out = layout.out_point(start_x, start_y);
        let end_out = layout.out_point(end_x, end_y);
        let (start_logical, start_clamped) = layout.logical_of_out(start_out);
        let (end_logical, end_clamped) = layout.logical_of_out(end_out);
        if start_clamped || end_clamped {
            self.note(
                LOSS_COORDINATE,
                "an arc radial outside the 16-bit range was clamped",
            );
        }
        match kind {
            NativeKind::Arc => {
                if !self.select_brush_for(None) {
                    return true;
                }
                if !self.select_pen_for(paint.stroke.as_ref()) {
                    return true;
                }
                self.record(META_ARC, |body| {
                    push_arc_body(body, low, high, start_logical, end_logical);
                });
            }
            NativeKind::Chord => {
                let stroke = self.shape_stroke(paint);
                if !self.select_brush_for(paint.fill.as_ref())
                    || !self.select_pen_for(stroke.as_ref())
                {
                    return true;
                }
                self.record(META_CHORD, |body| {
                    push_arc_body(body, low, high, start_logical, end_logical);
                });
            }
            NativeKind::Pie(_, _) => {
                let stroke = self.shape_stroke(paint);
                if !self.select_brush_for(paint.fill.as_ref())
                    || !self.select_pen_for(stroke.as_ref())
                {
                    return true;
                }
                self.record(META_PIE, |body| {
                    push_arc_body(body, low, high, start_logical, end_logical);
                });
            }
        }
        true
    }

    fn logical_box_with(
        &mut self,
        corners: &[(f64, f64); 4],
        layout: &Layout,
    ) -> Option<([i16; 2], [i16; 2])> {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for (x, y) in corners {
            if !x.is_finite() || !y.is_finite() {
                self.note(LOSS_COORDINATE, "a non-finite shape box was dropped");
                return None;
            }
            min_x = min_x.min(*x);
            min_y = min_y.min(*y);
            max_x = max_x.max(*x);
            max_y = max_y.max(*y);
        }
        let (low, low_clamped) = layout.logical_of_out((min_x, min_y));
        let (high, high_clamped) = layout.logical_of_out((max_x, max_y));
        if low_clamped || high_clamped {
            self.note(
                LOSS_COORDINATE,
                "a shape box outside the 16-bit range was clamped",
            );
        }
        Some((low, high))
    }

    fn emit_text(&mut self, text: &TextDraw, layout: &Layout) {
        if !(text.x.is_finite() && text.y.is_finite() && text.font_height.is_finite()) {
            self.note(
                LOSS_TEXT,
                "a text run with a non-finite placement was dropped",
            );
            return;
        }
        if text.font_height <= 0.0 {
            self.note(
                LOSS_TEXT,
                "a text run with a non-positive font height was dropped",
            );
            return;
        }
        let linear = layout.linear();
        let similarity = similarity_of(&linear);
        let (scale, angle) = match similarity {
            Some((scale, angle)) => (scale, angle),
            None => {
                self.note(
                    LOSS_TRANSFORM,
                    "a text run's skew or reflection cannot be carried; placed at its transformed anchor",
                );
                (1.0, 0.0)
            }
        };
        let out = layout.out_point(text.x, text.y);
        let (anchor, clamped) = layout.logical_of_out(out);
        if clamped {
            self.note(
                LOSS_COORDINATE,
                "a text position outside the 16-bit range was clamped",
            );
        }

        let height_out = text.font_height / layout.effective_scale * scale;
        let height_logical = layout.logical_dim(height_out);
        if layout.dim_clamped(height_out) {
            self.note(
                LOSS_TEXT,
                "a font height above the 16-bit range was clamped",
            );
        }

        let total_rotation = f64::from(text.rotation.unwrap_or(0)) + angle;
        let rounded = total_rotation.round();
        if (total_rotation - rounded).abs() > 0.05 {
            self.note(
                LOSS_TRANSFORM,
                "a fractional text rotation was rounded to whole degrees",
            );
        }
        let rotation_out = if text.rotation.is_none() && angle.abs() < 1e-9 {
            None
        } else {
            Some(if rounded >= f64::from(i32::MAX) {
                i32::MAX
            } else if rounded <= f64::from(i32::MIN) {
                i32::MIN
            } else {
                rounded as i32
            })
        };
        let escapement = match rotation_out {
            None => 0i16,
            Some(0) => 1, // any non-zero escapement below 10 tenths plays as 0
            Some(rotation) => {
                let value = -10i64 * i64::from(rotation);
                if value < i64::from(i16::MIN) || value > i64::from(i16::MAX) {
                    self.note(
                        LOSS_TEXT,
                        "a text rotation outside the pen escapement range was dropped",
                    );
                    0
                } else {
                    value as i16
                }
            }
        };

        let align = match text.anchor {
            TextAnchor::Middle => 0x0006u16,
            TextAnchor::End => 0x0002,
            TextAnchor::Start => 0,
        } | match text.baseline {
            BaselineMode::AtY => 0x0008,
            BaselineMode::Raised => 0,
        };

        let weight = if text.weight < i64::from(i16::MIN) || text.weight > i64::from(i16::MAX) {
            self.note(
                LOSS_TEXT,
                "a font weight outside the 16-bit range was clamped",
            );
            text.weight.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
        } else {
            text.weight as i16
        };

        let face_text = text.face.as_deref().unwrap_or("");
        let (face_bytes, face_loss) = encode_cp1252(face_text);
        let mut face = [0u8; 32];
        if face_loss || face_bytes.len() > 31 {
            self.note(
                LOSS_TEXT,
                "a font face name was truncated or substituted for Windows-1252",
            );
        }
        let take = face_bytes.len().min(31);
        face[..take].copy_from_slice(&face_bytes[..take]);

        let (mut content, content_loss) = encode_cp1252(&text.content);
        if content_loss {
            self.note(
                LOSS_TEXT,
                "characters outside Windows-1252 were replaced with '?'",
            );
        }
        if content.len() > i16::MAX as usize {
            content.truncate(i16::MAX as usize);
            self.note(LOSS_TEXT, "a text run was truncated to 32,767 bytes");
        }

        let key = FontKey {
            height: height_logical,
            escapement,
            weight,
            italic: u8::from(text.italic),
            underline: u8::from(text.underline),
            strikeout: u8::from(text.strikeout),
            face,
        };
        if !self.use_font(&key) {
            return;
        }
        let color = colorref(text.color);
        if self.dc.text_color != color {
            self.record(META_SETTEXTCOLOR, |body| push_u32(body, color));
            self.dc.text_color = color;
        }
        if self.dc.text_align != align {
            self.record(META_SETTEXTALIGN, |body| push_u16(body, align));
            self.dc.text_align = align;
        }
        self.record(META_TEXTOUT, |body| {
            push_i16(body, content.len() as i16);
            body.extend_from_slice(&content);
            if content.len() % 2 == 1 {
                body.push(0);
            }
            push_i16(body, anchor[1]);
            push_i16(body, anchor[0]);
        });
    }

    fn emit_image(&mut self, image: &ImageDraw, draw: &Draw, layout: &Layout) {
        if draw.paint.opacity != 1.0 {
            self.note(
                LOSS_OPACITY,
                "image run opacity is not carried; the image is drawn opaque",
            );
        }
        let (x, y, width, height) = match &image.arrangement {
            ImageArrangement::Calibrated {
                width,
                height,
                x,
                y,
            }
            | ImageArrangement::Placed {
                x,
                y,
                width,
                height,
            } => (*x, *y, *width, *height),
            ImageArrangement::BodyBounds {
                x,
                y,
                width,
                height,
            } => (*x as f64, *y, *width as f64, *height as f64),
            ImageArrangement::Device {
                destination,
                extent,
                ..
            } => (
                destination.x as f64,
                destination.y as f64,
                extent.x as f64,
                extent.y as f64,
            ),
        };
        if !finite4(x, y, width, height) || width == 0.0 || height == 0.0 {
            self.note(
                LOSS_IMAGE,
                "an image with a non-finite or empty placement was dropped",
            );
            return;
        }
        let corners = [
            layout.out_point(x, y),
            layout.out_point(x + width, y),
            layout.out_point(x + width, y + height),
            layout.out_point(x, y + height),
        ];
        if !corners
            .iter()
            .all(|(cx, cy)| cx.is_finite() && cy.is_finite())
        {
            self.note(
                LOSS_IMAGE,
                "an image placement outside the finite range was dropped",
            );
            return;
        }
        if !layout.axis_aligned() {
            self.note(
                LOSS_IMAGE,
                "a rotated or skewed image was drawn upright in its axis-aligned bounds",
            );
        }
        let Some((low, high)) = self.logical_box_with(&corners, layout) else {
            return;
        };
        let dest_x = low[0];
        let dest_y = low[1];
        let dest_width = i32::from(high[0]) - i32::from(low[0]);
        let dest_height = i32::from(high[1]) - i32::from(low[1]);
        if dest_width <= 0 || dest_height <= 0 {
            self.note(LOSS_IMAGE, "an image with an empty destination was dropped");
            return;
        }
        if dest_width > 32767 || dest_height > 32767 {
            self.note(
                LOSS_IMAGE,
                "an image destination above the 16-bit range was dropped",
            );
            return;
        }
        let (pixel_width, pixel_height, rgba) = match decode_png_raster(&image.raster) {
            Ok(decoded) => decoded,
            Err(detail) => {
                self.note(LOSS_IMAGE, detail);
                return;
            }
        };
        let Some((dib, translucent)) = rgb24_dib(pixel_width, pixel_height, &rgba) else {
            self.note(LOSS_IMAGE, "the image raster is too large for a DIB");
            return;
        };
        if translucent {
            self.note(
                LOSS_OPACITY,
                "a translucent raster image was composited over white",
            );
        }
        let source_width = pixel_width as i16;
        let source_height = pixel_height as i16;
        self.record(META_STRETCHDIB, |body| {
            push_u32(body, SRCCOPY);
            push_u16(body, 0); // DIB_RGB_COLORS
            push_i16(body, source_height);
            push_i16(body, source_width);
            push_i16(body, 0); // ySrc
            push_i16(body, 0); // xSrc
            push_i16(body, dest_height as i16);
            push_i16(body, dest_width as i16);
            push_i16(body, dest_y);
            push_i16(body, dest_x);
            body.extend_from_slice(&dib);
        });
    }

    fn emit_bare_rect(&mut self, rect: &eikogram::BareRect, layout: &Layout) {
        let (Ok(x), Ok(y), Ok(width), Ok(height)) = (
            rect.x.parse::<f64>(),
            rect.y.parse::<f64>(),
            rect.width.parse::<f64>(),
            rect.height.parse::<f64>(),
        ) else {
            self.note(
                LOSS_PAINT,
                "a textual provenance rectangle with non-numeric attributes was dropped",
            );
            return;
        };
        if !finite4(x, y, width, height) {
            self.note(
                LOSS_COORDINATE,
                "a provenance rectangle with non-finite dimensions was dropped",
            );
            return;
        }
        let fill = rect.fill.trim();
        if fill.eq_ignore_ascii_case("none") || fill.is_empty() {
            self.note(
                LOSS_PAINT,
                "a provenance rectangle with no fill was dropped",
            );
            return;
        }
        let Some(color) = parse_hex_color(fill) else {
            self.note(
                LOSS_PAINT,
                format!("a provenance rectangle fill {fill:?} is not a hex colour; dropped"),
            );
            return;
        };
        // The provenance rectangle's textual attributes are output-space
        // values: they are not divided by the canvas scale.
        let local = Layout {
            effective_scale: 1.0,
            origin: (0.0, 0.0),
            world: Matrix::identity(),
            group: layout.group,
            preamble: layout.preamble,
            fit: layout.fit,
            k: layout.k,
            vp_org: layout.vp_org,
        };
        let corners = [
            local.out_point(x, y),
            local.out_point(x + width, y),
            local.out_point(x + width, y + height),
            local.out_point(x, y + height),
        ];
        let Some((low, high)) = self.logical_box_with(&corners, &local) else {
            return;
        };
        let paint = PaintSpec {
            fill: Some(FillSpec::Solid(color)),
            stroke: None,
        };
        self.emit_rect(low, high, &paint);
    }

    fn emit_area_contours(&mut self, contours: &[Contour], paint: &PaintSpec, layout: &Layout) {
        let mut polygons: Vec<Vec<[i16; 2]>> = Vec::new();
        for contour in contours {
            let mut logical = self.logical_points(&contour.points, layout);
            if logical.len() >= 2 && logical.first() == logical.last() {
                logical.pop();
            }
            if logical.len() >= 2 {
                polygons.push(logical);
            }
        }
        if polygons.is_empty() {
            self.note(LOSS_PATH, "a filled shape had no drawable contours");
            return;
        }
        let stroke = self.shape_stroke(paint);
        if !self.select_brush_for(paint.fill.as_ref()) || !self.select_pen_for(stroke.as_ref()) {
            return;
        }
        if polygons.len() == 1 {
            self.emit_polygon_record(&polygons[0]);
            return;
        }
        let mut index = 0;
        while index < polygons.len() {
            let mut chunk: Vec<&Vec<[i16; 2]>> = Vec::new();
            let mut points = 0usize;
            while index < polygons.len() && chunk.len() < usize::from(u16::MAX) {
                let next = polygons[index].len();
                if !chunk.is_empty() && points + next > MAX_CHUNK_POINTS {
                    break;
                }
                points += next;
                chunk.push(&polygons[index]);
                index += 1;
            }
            let chunk_refs: Vec<Vec<[i16; 2]>> = chunk.into_iter().cloned().collect();
            self.emit_poly_polygon_record(&chunk_refs);
        }
    }
}

fn push_arc_body(
    body: &mut Vec<u8>,
    low: [i16; 2],
    high: [i16; 2],
    start: [i16; 2],
    end: [i16; 2],
) {
    // The wire order is YEnd, XEnd, YStart, XStart, Bottom, Right, Top, Left.
    push_i16(body, end[1]);
    push_i16(body, end[0]);
    push_i16(body, start[1]);
    push_i16(body, start[0]);
    push_i16(body, high[1]);
    push_i16(body, high[0]);
    push_i16(body, low[1]);
    push_i16(body, low[0]);
}

fn similarity_of(linear: &Matrix) -> Option<(f64, f64)> {
    let scale = (linear.m11 * linear.m11 + linear.m12 * linear.m12).sqrt();
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let tolerance = 1e-6 * scale.max(1.0);
    if (linear.m22 - linear.m11).abs() > tolerance || (linear.m21 + linear.m12).abs() > tolerance {
        return None;
    }
    let determinant = linear.m11 * linear.m22 - linear.m12 * linear.m21;
    if determinant <= 0.0 {
        return None;
    }
    Some((scale, linear.m12.atan2(linear.m11).to_degrees()))
}

fn parse_hex_color(value: &str) -> Option<Color> {
    let hex = value.trim().strip_prefix('#')?;
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some(Color::new(r, g, b))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color::new(r, g, b))
        }
        _ => None,
    }
}

/// Cuts a polyline into its dash runs following `pattern` (dash, gap, ...),
/// returning `None` when the pattern would need more than [`MAX_DASHES`]
/// runs.
fn dash_polyline(points: &[(f64, f64)], pattern: &[f64]) -> Option<Vec<Vec<(f64, f64)>>> {
    let cleaned: Vec<f64> = pattern
        .iter()
        .copied()
        .filter(|value| value.is_finite() && *value > 0.0)
        .collect();
    if cleaned.is_empty() || points.len() < 2 {
        return Some(Vec::new());
    }
    let mut pattern = cleaned;
    if pattern.len() % 2 == 1 {
        let repeated = pattern.clone();
        pattern.extend(repeated);
    }
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut current: Vec<(f64, f64)> = Vec::new();
    let mut index = 0usize;
    let mut remaining = pattern[0];
    let mut drawing = true;
    let push_run = |run: &mut Vec<(f64, f64)>, runs: &mut Vec<Vec<(f64, f64)>>| -> bool {
        if run.len() >= 2 {
            if runs.len() >= MAX_DASHES {
                return false;
            }
            runs.push(std::mem::take(run));
        } else {
            run.clear();
        }
        true
    };
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let length = (dx * dx + dy * dy).sqrt();
        if !length.is_finite() || length <= 0.0 {
            continue;
        }
        let mut position = 0.0f64;
        while position < length {
            let step = remaining.min(length - position);
            let next = position + step;
            let point_at = |at: f64| -> (f64, f64) {
                let ratio = at / length;
                (a.0 + dx * ratio, a.1 + dy * ratio)
            };
            if drawing {
                if current.is_empty() {
                    push_point(&mut current, point_at(position));
                }
                push_point(&mut current, point_at(next));
            }
            position = next;
            remaining -= step;
            if remaining <= 1e-12 {
                if drawing && !push_run(&mut current, &mut runs) {
                    return None;
                }
                drawing = !drawing;
                index = (index + 1) % pattern.len();
                remaining = pattern[index];
                if drawing {
                    current.clear();
                    push_point(&mut current, point_at(position));
                }
            }
        }
    }
    if drawing && !push_run(&mut current, &mut runs) {
        return None;
    }
    Some(runs)
}
