//! WMF playback into the Eikogram Drawing Model (claricle/claricle#191).
//!
//! This is the standard/placeable WMF counterpart of the EMF projection in
//! [`super::transform`]: it walks a parsed [`crate::wmf::Document`] — never a
//! byte re-parse — and lifts the record stream into an [`eikogram::Drawing`]
//! together with a [`LossReport`]. The projection is `ToDrawing`-style: the
//! `eikogram::ToDrawing` impl returns the drawing only when nothing was lost;
//! [`playback`] always returns the `(Drawing, LossReport)` pair so a caller
//! can inspect partial drawings.
//!
//! ## Playback semantics
//!
//! * **Canvas** — a placeable metafile uses its bounding box as the canvas
//!   and its corner as the preamble anchor, exactly as the EMF projection
//!   uses the header bounds. A standard-only metafile has no declared bounds:
//!   the canvas is the bounding box of the drawn items (at least 1 x 1) and
//!   the preamble shifts it to the origin.
//! * **Coordinates** — the full GDI logical-to-device transform is applied:
//!   mapping mode, window/viewport origins and extents. Metric modes scale
//!   through the placeable header's `inch` (device units per inch; 96 when
//!   absent or zero). `MM_ISOTROPIC` uses the smaller of the two axis scales
//!   so x and y units stay equal and fit the viewport; `MM_ANISOTROPIC` uses
//!   each axis ratio independently. Window and viewport extents default to
//!   1:1. A zero extent falls back to 1:1 rather than dividing by zero.
//! * **State** — `SaveDC` snapshots the complete device context (including
//!   the coordinate state and the clip); `RestoreDC` addresses saved levels
//!   with GDI's negative-relative/positive-absolute rule. Saved levels are
//!   not popped, matching the crate's EMF device-context convention.
//! * **Objects** — creation records occupy the object-table slot the parser
//!   assigned ([`crate::wmf::Record::object_index`]); `SelectObject` and
//!   `DeleteObject` address those slots, and stock objects are selected with
//!   the high bit set (`0x8000`..`0x8008`). Defaults are the GDI initial
//!   state: a solid black one-unit pen, a solid white brush, a 12-unit
//!   default font, black text on white, opaque background mode, and the
//!   `MM_TEXT` identity mapping.
//! * **Paint** — closed shapes paint the current brush as fill and the
//!   current pen as stroke; open paths (polyline, line, arc) stroke only.
//!   Null pens emit no stroke and hollow brushes emit `FillStyle::None`.
//!   Hatch brushes emit a `DefineHatchPattern` and fill through its id;
//!   pattern and DIB-pattern brushes decode their bitmap to a PNG and fill
//!   through a `DefineRasterPattern` (`img-<id>-ref`, the EMF convention).
//! * **Raster** — `BitBlt`, `StretchBlt`, `DIBBitBlt`, `DIBStretchBlt`,
//!   `SetDibToDev` and `StretchDib` lower their source bitmap to an
//!   `ImageDraw` with `ImageArrangement::Calibrated` at the mapped
//!   destination rectangle. `PatBlt` paints its rectangle with the current
//!   brush for `PATCOPY` and a solid colour for `BLACKNESS`/`WHITENESS`.
//!   `SetPixel` lowers to a one-unit filled square at the mapped point.
//!   `SRCCOPY` is the only bitmap transfer operation lowered to an image.
//! * **Text** — `TextOut` and `ExtTextOut` emit a `TextDraw` at the mapped
//!   reference point with the selected font's family, height, weight,
//!   italic/underline/strikeout, escapement rotation, the text colour and
//!   the alignment flags. `ETO_OPAQUE` emits the background rectangle first;
//!   `ETO_CLIPPED` defines a clip for the text run alone.
//! * **Clipping and regions** — `IntersectClipRect` intersects the current
//!   clip and defines a new `ClipDef` (the BSD-rand id stream the EMF
//!   projection uses, so ids are deterministic). Region objects keep their
//!   scanline spans: `SelectClipRegion` defines the region path as the clip,
//!   `FillRegion` and `PaintRegion` fill the region path, and `FrameRegion`
//!   strokes the region outline with a solid brush at the larger of the two
//!   frame extents.
//!
//! ## Determinism and failure
//!
//! Output is deterministic: the object table is ordered, pattern and hatch
//! ids are allocated in record order, and clip ids come from the crate's
//! BSD-rand table. The walk never panics. Framing damage (truncated records,
//! an invalid or missing EOF) fails the whole projection with
//! [`PlaybackFailure::Decode`], mirroring the EMF renderer; a degenerate
//! placeable box (or a standard-only metafile with nothing drawn) fails with
//! [`PlaybackFailure::Dimension`]. Everything reproducible that the drawing
//! model cannot express is reported in the [`LossReport`] with the stable
//! `wmf-*` codes below.
//!
//! ## Loss codes
//!
//! | Code | Meaning |
//! | --- | --- |
//! | `wmf-record-malformed` | a recognized record whose typed payload failed to decode was skipped |
//! | `wmf-record-unsupported` | an unknown or unplayed WMF record function was skipped |
//! | `wmf-escape-unsupported` | a `META_ESCAPE` printer escape was not played |
//! | `wmf-version-unsupported` | the header version is neither `0x0100` nor `0x0300` |
//! | `wmf-dib-version-unsupported` | a DIB-bearing record occurs in version `0x0100` |
//! | `wmf-placeable-checksum-mismatch` | the placeable checksum did not match its bytes |
//! | `wmf-map-mode-unsupported` | `SetMapMode` carried an unknown mode; treated as `MM_TEXT` |
//! | `wmf-scale-extent-invalid` | `ScaleWindowExt`/`ScaleViewportExt` had a zero denominator |
//! | `wmf-object-invalid` | a record referenced a missing or wrong-kind object |
//! | `wmf-object-table-full` | an object creator found no free slot (no index assigned) |
//! | `wmf-stock-object-unknown` | `SelectObject` named an unknown stock object |
//! | `wmf-restore-dc-invalid` | `RestoreDC` addressed a level that does not exist |
//! | `wmf-clip-exclude-unsupported` | `ExcludeClipRect` cannot be expressed as a clip shape |
//! | `wmf-region-invert-unsupported` | `InvertRegion` requires pixel inversion |
//! | `wmf-region-frame-unsupported` | `FrameRegion` with a non-solid or hollow brush |
//! | `wmf-flood-fill-unsupported` | `FloodFill`/`ExtFloodFill` need a source surface |
//! | `wmf-raster-op-unsupported` | a raster operation other than the played ones |
//! | `wmf-bitmap-source-absent` | a bitmap transfer without an embedded source bitmap |
//! | `wmf-bitmap-crop-unsupported` | the source rectangle is offset from or smaller than the bitmap |
//! | `wmf-dib-unsupported` | a bitmap or DIB payload that cannot be decoded |
//! | `wmf-palette-missing` | palette-indexed pixels without a usable selected palette |
//! | `wmf-palette-not-selected` | a palette mutation record with no selected palette |
//! | `wmf-poly-invalid` | polygon counts disagree with the point array |
//! | `wmf-text-glyph-index` | `ExtTextOut` with `ETO_GLYPH_INDEX` is not played as text |
//! | `wmf-text-charset-unsupported` | non-ANSI text bytes were decoded as Windows-1252 |
//! | `wmf-text-spacing-ignored` | character spacing (`Dx`, char extra, justification) is ignored |
//! | `wmf-text-options-unsupported` | text option bits or `TA_UPDATECP` are not represented |
//! | `wmf-pen-style-unsupported` | a pen style outside `PS_SOLID`..`PS_INSIDEFRAME` |
//! | `wmf-brush-style-unsupported` | a `CreateBrushIndirect` style that is not solid/null/hatched |
//! | `wmf-rop2-unsupported` | `SetRop2` with a mix mode other than `R2_COPYPEN` |
//! | `wmf-poly-fill-mode-unsupported` | `SetPolyFillMode` other than alternate |
//! | `wmf-layout-unsupported` | `SetLayout` other than left-to-right |

use std::collections::BTreeMap;

use eikogram::{
    Arrangement, Canvas, ClipDef, ClipShape, Color, CoordJoin, Dash, Draw, DrawBody, Drawing, Fill,
    FillStyle, HatchPatternDef, ImageArrangement, ImageDraw, Item, LineCap, LineJoin, LossReport,
    PathDraw, PathGeometry, PathPaint, Preamble, Raster, RasterFormat, RasterPatternDef, Segment,
    ShapeDraw, ShapeKind, Stroke, TextAnchor, TextDraw, ToDrawing, Width,
};

use super::raster::{self, Decoded};
use super::state::BsdRand;
use super::transform::{cp1252_to_utf8, hatch_style_of};
use crate::wmf::{
    self,
    bitmap::{BitmapRecord, Blt, SetDibToDev, StretchBlt, StretchDib},
    brush::{BrushRecord, DibPatternBrush, PatternBrush},
    geometry::{GeometryRecord, Point},
    region::{Region, RegionRecord},
    state::{Font as WireFont, Palette as WirePalette, StateRecord},
    text::{TextRecord, TextRectangle},
    TypedRecord,
};
use crate::PaletteEntry;

// The reverse projection (Drawing -> WMF bytes) lives in its own module; the
// entry points and loss codes are re-exported here beside playback so the two
// directions share one path.
pub use super::wmf_write::{
    drawing_to_wmf, write_wmf, LoweredWmf, LOSS_CANVAS, LOSS_CLIP, LOSS_COORDINATE, LOSS_DASH,
    LOSS_FILL, LOSS_IMAGE, LOSS_OBJECTS, LOSS_OPACITY, LOSS_PAINT, LOSS_PATH, LOSS_PATTERN,
    LOSS_STATE, LOSS_STROKE, LOSS_TEXT, LOSS_TRANSFORM, LOSS_WRITE_BOUNDS,
};

// ---------------------------------------------------------------------------
// Stable loss codes
// ---------------------------------------------------------------------------

pub const LOSS_RECORD_MALFORMED: &str = "wmf-record-malformed";
pub const LOSS_RECORD_UNSUPPORTED: &str = "wmf-record-unsupported";
pub const LOSS_ESCAPE_UNSUPPORTED: &str = "wmf-escape-unsupported";
pub const LOSS_VERSION_UNSUPPORTED: &str = "wmf-version-unsupported";
pub const LOSS_DIB_VERSION_UNSUPPORTED: &str = "wmf-dib-version-unsupported";
pub const LOSS_PLACEABLE_CHECKSUM_MISMATCH: &str = "wmf-placeable-checksum-mismatch";
pub const LOSS_MAP_MODE_UNSUPPORTED: &str = "wmf-map-mode-unsupported";
pub const LOSS_SCALE_EXTENT_INVALID: &str = "wmf-scale-extent-invalid";
pub const LOSS_OBJECT_INVALID: &str = "wmf-object-invalid";
pub const LOSS_OBJECT_TABLE_FULL: &str = "wmf-object-table-full";
pub const LOSS_STOCK_OBJECT_UNKNOWN: &str = "wmf-stock-object-unknown";
pub const LOSS_RESTORE_DC_INVALID: &str = "wmf-restore-dc-invalid";
pub const LOSS_CLIP_EXCLUDE_UNSUPPORTED: &str = "wmf-clip-exclude-unsupported";
pub const LOSS_REGION_INVERT_UNSUPPORTED: &str = "wmf-region-invert-unsupported";
pub const LOSS_REGION_FRAME_UNSUPPORTED: &str = "wmf-region-frame-unsupported";
pub const LOSS_FLOOD_FILL_UNSUPPORTED: &str = "wmf-flood-fill-unsupported";
pub const LOSS_RASTER_OP_UNSUPPORTED: &str = "wmf-raster-op-unsupported";
pub const LOSS_BITMAP_SOURCE_ABSENT: &str = "wmf-bitmap-source-absent";
pub const LOSS_BITMAP_CROP_UNSUPPORTED: &str = "wmf-bitmap-crop-unsupported";
pub const LOSS_DIB_UNSUPPORTED: &str = "wmf-dib-unsupported";
pub const LOSS_PALETTE_MISSING: &str = "wmf-palette-missing";
pub const LOSS_PALETTE_NOT_SELECTED: &str = "wmf-palette-not-selected";
pub const LOSS_POLY_INVALID: &str = "wmf-poly-invalid";
pub const LOSS_TEXT_GLYPH_INDEX: &str = "wmf-text-glyph-index";
pub const LOSS_TEXT_CHARSET: &str = "wmf-text-charset-unsupported";
pub const LOSS_TEXT_SPACING: &str = "wmf-text-spacing-ignored";
pub const LOSS_TEXT_OPTIONS: &str = "wmf-text-options-unsupported";
pub const LOSS_PEN_STYLE_UNSUPPORTED: &str = "wmf-pen-style-unsupported";
pub const LOSS_BRUSH_STYLE_UNSUPPORTED: &str = "wmf-brush-style-unsupported";
pub const LOSS_ROP2_UNSUPPORTED: &str = "wmf-rop2-unsupported";
pub const LOSS_POLY_FILL_MODE_UNSUPPORTED: &str = "wmf-poly-fill-mode-unsupported";
pub const LOSS_LAYOUT_UNSUPPORTED: &str = "wmf-layout-unsupported";

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// The units-per-inch assumed for metric mapping modes when no placeable
/// header (or a zero `inch`) supplies a device resolution.
const DEFAULT_UNITS_PER_INCH: f64 = 96.0;

const SRCCOPY: u32 = 0x00CC_0020;
const PATCOPY: u32 = 0x00F0_0021;
const BLACKNESS: u32 = 0x0000_0042;
const WHITENESS: u32 = 0x00FF_0062;
const R2_COPYPEN: u16 = 0x000D;

/// A whole-projection WMF playback failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackFailure {
    /// The record stream is incomplete or its framing is damaged.
    Decode(String),
    /// The canvas dimensions cannot be established (degenerate placeable
    /// bounds, or a standard-only metafile with nothing drawn).
    Dimension(String),
}

impl std::fmt::Display for PlaybackFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaybackFailure::Decode(message) | PlaybackFailure::Dimension(message) => {
                write!(f, "{message}")
            }
        }
    }
}

impl std::error::Error for PlaybackFailure {}

/// Plays a parsed standard/placeable WMF metafile into an Eikogram Drawing
/// and a loss report.
///
/// # Errors
///
/// Fails with [`PlaybackFailure::Decode`] when the metafile's record stream
/// is truncated or lacks a valid EOF, and with [`PlaybackFailure::Dimension`]
/// when no positive canvas can be established.
pub fn playback(document: &wmf::Document) -> Result<(Drawing, LossReport), PlaybackFailure> {
    let mut loss = LossReport::faithful();
    for diagnostic in document.diagnostics() {
        match &diagnostic.kind {
            wmf::DiagnosticKind::TruncatedRecordHead { .. }
            | wmf::DiagnosticKind::RecordSizeTooSmall { .. }
            | wmf::DiagnosticKind::TruncatedRecord { .. }
            | wmf::DiagnosticKind::InvalidEof
            | wmf::DiagnosticKind::MissingEof => {
                return Err(PlaybackFailure::Decode(format!(
                    "WMF record at offset {}: {:?}",
                    diagnostic.offset, diagnostic.kind
                )));
            }
            // Handled while walking the record stream itself.
            wmf::DiagnosticKind::MalformedRecord | wmf::DiagnosticKind::Object(_) => {}
            // Header Size and MaxRecord drift are advisory lengths; the walk
            // is bounded by the actual record framing.
            wmf::DiagnosticKind::HeaderSizeMismatch { .. }
            | wmf::DiagnosticKind::MaxRecordMismatch { .. } => {}
            wmf::DiagnosticKind::UnsupportedVersion { version } => {
                loss.push(
                    LOSS_VERSION_UNSUPPORTED,
                    format!("header version 0x{version:04x} is not a supported WMF version"),
                );
            }
            wmf::DiagnosticKind::DibUnsupportedByVersion { version } => {
                loss.push(
                    LOSS_DIB_VERSION_UNSUPPORTED,
                    format!(
                        "DIB-bearing record at offset {} occurs in version 0x{version:04x}",
                        diagnostic.offset
                    ),
                );
            }
            wmf::DiagnosticKind::PlaceableChecksumMismatch { expected, found } => {
                loss.push(
                    LOSS_PLACEABLE_CHECKSUM_MISMATCH,
                    format!("placeable checksum 0x{found:04x} does not match 0x{expected:04x}"),
                );
            }
        }
    }
    let units_per_inch = document
        .placeable_header()
        .map(|header| {
            if header.inch > 0 {
                f64::from(header.inch)
            } else {
                DEFAULT_UNITS_PER_INCH
            }
        })
        .unwrap_or(DEFAULT_UNITS_PER_INCH);
    let mut state = Playback {
        objects: BTreeMap::new(),
        dc: DcState::default(),
        stack: Vec::new(),
        items: Vec::new(),
        loss,
        rand: BsdRand::default(),
        hatch_counter: 0,
        next_pattern_id: 1,
        current: (0.0, 0.0),
        units_per_inch,
    };
    for record in document.records() {
        state.visit(record);
    }
    state.finish(document)
}

impl ToDrawing for wmf::Document {
    fn to_drawing(&self) -> Result<Drawing, LossReport> {
        match playback(self) {
            Ok((drawing, loss)) if loss.is_faithful() => Ok(drawing),
            Ok((_, loss)) => Err(loss),
            Err(failure) => Err(LossReport::loss("wmf-playback", failure.to_string())),
        }
    }
}

// ---------------------------------------------------------------------------
// Device context and object values
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct PenValue {
    style: u16,
    width_x: i16,
    color: Color,
}

impl Default for PenValue {
    fn default() -> Self {
        PenValue {
            style: 0,
            width_x: 1,
            color: Color::black(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum BrushValue {
    Solid(Color),
    Null,
    Hatch { color: Color, hatch: u16 },
    Pattern { reference: String },
}

impl Default for BrushValue {
    fn default() -> Self {
        BrushValue::Solid(Color::white())
    }
}

#[derive(Clone, Debug, PartialEq)]
struct FontValue {
    face: Option<String>,
    height: i32,
    weight: i32,
    italic: bool,
    underline: bool,
    strikeout: bool,
    escapement: i32,
    charset: u8,
}

impl Default for FontValue {
    fn default() -> Self {
        FontValue {
            face: None,
            height: 12,
            weight: 0,
            italic: false,
            underline: false,
            strikeout: false,
            escapement: 0,
            charset: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PaletteValue {
    entries: Vec<PaletteEntry>,
}

impl PaletteValue {
    fn colors(&self) -> Vec<Color> {
        self.entries
            .iter()
            .map(|entry| Color::new(entry.red, entry.green, entry.blue))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Object {
    Pen(PenValue),
    Brush(BrushValue),
    Font(FontValue),
    Palette(PaletteValue),
    Region(Region),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FittedBox {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl FittedBox {
    fn right(&self) -> f64 {
        self.x + self.width
    }
    fn bottom(&self) -> f64 {
        self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ClipValue {
    id: u32,
    bounds: FittedBox,
}

#[derive(Clone, Debug, PartialEq)]
struct DcState {
    pen: PenValue,
    brush: BrushValue,
    font: FontValue,
    text_color: Color,
    bk_color: Color,
    bk_mode: u32,
    poly_fill_mode: u32,
    text_align: u32,
    map_mode: u32,
    window_org: (i32, i32),
    window_ext: (i32, i32),
    viewport_org: (i32, i32),
    viewport_ext: (i32, i32),
    clip: Option<ClipValue>,
    palette: Option<PaletteValue>,
    selected_palette: Option<u16>,
}

impl Default for DcState {
    fn default() -> Self {
        DcState {
            pen: PenValue::default(),
            brush: BrushValue::default(),
            font: FontValue::default(),
            text_color: Color::black(),
            bk_color: Color::white(),
            bk_mode: 2, // OPAQUE
            poly_fill_mode: 1,
            text_align: 0,
            map_mode: 1, // MM_TEXT
            window_org: (0, 0),
            window_ext: (1, 1),
            viewport_org: (0, 0),
            viewport_ext: (1, 1),
            clip: None,
            palette: None,
            selected_palette: None,
        }
    }
}

struct Playback {
    objects: BTreeMap<u16, Object>,
    dc: DcState,
    stack: Vec<DcState>,
    items: Vec<Item>,
    loss: LossReport,
    rand: BsdRand,
    hatch_counter: u32,
    next_pattern_id: u32,
    /// Current drawing position in logical units.
    current: (f64, f64),
    units_per_inch: f64,
}

// ---------------------------------------------------------------------------
// Raster payloads
// ---------------------------------------------------------------------------

enum RasterImage {
    Rgba {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    Raster(Raster),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RasterIssue {
    Unsupported,
    PaletteMissing,
}

struct PixelGrid<'a> {
    data: &'a [u8],
    width: usize,
    rows: usize,
    bit_count: usize,
    row_stride: usize,
    top_down: bool,
    lookup: Option<&'a [Option<[u8; 4]>]>,
    strict_palette: bool,
}

impl PixelGrid<'_> {
    fn decode(&self) -> Result<Vec<u8>, RasterIssue> {
        let pixels = self
            .width
            .checked_mul(self.rows)
            .and_then(|count| count.checked_mul(4))
            .ok_or(RasterIssue::Unsupported)?;
        let mut rgba = vec![0u8; pixels];
        for row in 0..self.rows {
            let source_row = if self.top_down {
                row
            } else {
                self.rows - 1 - row
            };
            let row_start = source_row
                .checked_mul(self.row_stride)
                .ok_or(RasterIssue::Unsupported)?;
            let out_row = row
                .checked_mul(self.width)
                .and_then(|count| count.checked_mul(4))
                .ok_or(RasterIssue::Unsupported)?;
            for x in 0..self.width {
                let out = out_row + x * 4;
                match self.bit_count {
                    1 | 4 | 8 => {
                        let index = match self.bit_count {
                            1 => {
                                let byte = self.byte(row_start + x / 8)?;
                                usize::from((byte >> (7 - (x % 8))) & 1)
                            }
                            4 => {
                                let byte = self.byte(row_start + x / 2)?;
                                usize::from(if x % 2 == 0 { byte >> 4 } else { byte & 0x0f })
                            }
                            _ => usize::from(self.byte(row_start + x)?),
                        };
                        let Some(table) = self.lookup else {
                            return Err(RasterIssue::Unsupported);
                        };
                        let color = match table.get(index).copied().flatten() {
                            Some(color) => color,
                            None if self.strict_palette => return Err(RasterIssue::PaletteMissing),
                            None => [0, 0, 0, 255],
                        };
                        rgba[out..out + 4].copy_from_slice(&color);
                    }
                    16 => {
                        let lo = self.byte(row_start + x * 2)?;
                        let hi = self.byte(row_start + x * 2 + 1)?;
                        rgba[out] = (hi & 0x7c) << 1;
                        rgba[out + 1] = ((lo >> 5) | ((hi & 0x03) << 3)) << 3;
                        rgba[out + 2] = (lo & 0x1f) << 3;
                        rgba[out + 3] = 255;
                    }
                    24 => {
                        rgba[out] = self.byte(row_start + x * 3 + 2)?;
                        rgba[out + 1] = self.byte(row_start + x * 3 + 1)?;
                        rgba[out + 2] = self.byte(row_start + x * 3)?;
                        rgba[out + 3] = 255;
                    }
                    _ => {
                        rgba[out] = self.byte(row_start + x * 4 + 2)?;
                        rgba[out + 1] = self.byte(row_start + x * 4 + 1)?;
                        rgba[out + 2] = self.byte(row_start + x * 4)?;
                        rgba[out + 3] = self.byte(row_start + x * 4 + 3)?;
                    }
                }
            }
        }
        normalize_alpha(&mut rgba);
        Ok(rgba)
    }

    fn byte(&self, at: usize) -> Result<u8, RasterIssue> {
        self.data.get(at).copied().ok_or(RasterIssue::Unsupported)
    }
}

fn normalize_alpha(rgba: &mut [u8]) {
    if rgba.chunks_exact(4).all(|pixel| pixel[3] == 0) {
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
}

struct DibInfo {
    header_size: usize,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    image_size: u32,
    colors_used: u32,
    core: bool,
}

fn read_u16(raw: &[u8], at: usize) -> Option<u16> {
    raw.get(at..at + 2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(raw: &[u8], at: usize) -> Option<u32> {
    raw.get(at..at + 4)
        .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn parse_dib_info(raw: &[u8]) -> Option<DibInfo> {
    let header_size = usize::try_from(read_u32(raw, 0)?).ok()?;
    if header_size == 12 {
        return Some(DibInfo {
            header_size,
            width: i32::from(read_u16(raw, 4)?),
            height: i32::from(read_u16(raw, 6)?),
            planes: read_u16(raw, 8)?,
            bit_count: read_u16(raw, 10)?,
            compression: 0,
            image_size: 0,
            colors_used: 0,
            core: true,
        });
    }
    if header_size < 40 || header_size > raw.len() {
        return None;
    }
    Some(DibInfo {
        header_size,
        width: read_u32(raw, 4)? as i32,
        height: read_u32(raw, 8)? as i32,
        planes: read_u16(raw, 12)?,
        bit_count: read_u16(raw, 14)?,
        compression: read_u32(raw, 16)?,
        image_size: read_u32(raw, 20)?,
        colors_used: read_u32(raw, 32)?,
        core: false,
    })
}

fn decode_dib_rgba(
    raw: &[u8],
    color_usage: u16,
    palette: Option<&[Color]>,
) -> Result<RasterImage, RasterIssue> {
    let info = parse_dib_info(raw).ok_or(RasterIssue::Unsupported)?;
    if info.width <= 0 || info.height == 0 || info.planes != 1 {
        return Err(RasterIssue::Unsupported);
    }
    if info.compression == 4 || info.compression == 5 {
        if color_usage != 0 || info.header_size > raw.len() {
            return Err(RasterIssue::Unsupported);
        }
        let payload_end = if info.image_size > 0 {
            let size = usize::try_from(info.image_size).map_err(|_| RasterIssue::Unsupported)?;
            let end = info
                .header_size
                .checked_add(size)
                .ok_or(RasterIssue::Unsupported)?;
            if end > raw.len() {
                return Err(RasterIssue::Unsupported);
            }
            end
        } else {
            raw.len()
        };
        let payload = raw[info.header_size..payload_end].to_vec();
        let format = if info.compression == 4 {
            RasterFormat::Jpeg { zero_padded: false }
        } else {
            RasterFormat::Png
        };
        return Ok(RasterImage::Raster(Raster { format, payload }));
    }
    let bit_count = usize::from(info.bit_count);
    if !matches!(bit_count, 1 | 4 | 8 | 16 | 24 | 32) || !matches!(info.compression, 0 | 3) {
        return Err(RasterIssue::Unsupported);
    }
    if info.compression == 3 {
        if color_usage != 0 {
            return Err(RasterIssue::Unsupported);
        }
        if let Some(Decoded::Rgba {
            width,
            height,
            rgba,
        }) = raster::decode_dib(raw, None, None)
        {
            if width > 0 && height > 0 {
                return Ok(RasterImage::Rgba {
                    width: width as u32,
                    height: height as u32,
                    rgba,
                });
            }
        }
        return Err(RasterIssue::Unsupported);
    }
    let width = info.width as usize;
    let rows = info.height.unsigned_abs() as usize;
    let top_down = info.height < 0;
    let row_bits = width
        .checked_mul(bit_count)
        .ok_or(RasterIssue::Unsupported)?;
    let row_stride = row_bits.checked_add(31).ok_or(RasterIssue::Unsupported)? / 32 * 4;
    let mut lookup: Option<Vec<Option<[u8; 4]>>> = None;
    let mut strict_palette = false;
    let pixel_start = if bit_count <= 8 {
        let entry_size = if info.core { 3 } else { 4 };
        let maximum = 1usize << bit_count;
        let table_count = match color_usage {
            0 => {
                if info.core || info.colors_used == 0 {
                    maximum
                } else {
                    usize::try_from(info.colors_used)
                        .map_err(|_| RasterIssue::Unsupported)?
                        .min(maximum)
                }
            }
            1 => {
                if info.core {
                    return Err(RasterIssue::Unsupported);
                }
                if info.colors_used == 0 {
                    maximum
                } else {
                    usize::try_from(info.colors_used)
                        .map_err(|_| RasterIssue::Unsupported)?
                        .min(maximum)
                }
            }
            2 => {
                if info.core {
                    return Err(RasterIssue::Unsupported);
                }
                0
            }
            _ => return Err(RasterIssue::Unsupported),
        };
        let table_entry = if color_usage == 1 { 2 } else { entry_size };
        let table_bytes = table_count
            .checked_mul(table_entry)
            .ok_or(RasterIssue::Unsupported)?;
        let pixel_start = info
            .header_size
            .checked_add(table_bytes)
            .ok_or(RasterIssue::Unsupported)?;
        if pixel_start > raw.len() {
            return Err(RasterIssue::Unsupported);
        }
        let mut table: Vec<Option<[u8; 4]>> = vec![None; maximum];
        match color_usage {
            0 => {
                for (index, slot) in table.iter_mut().enumerate().take(table_count) {
                    let at = info.header_size + index * entry_size;
                    let bytes = raw
                        .get(at..at + entry_size)
                        .ok_or(RasterIssue::Unsupported)?;
                    *slot = Some(if info.core {
                        [bytes[0], bytes[1], bytes[2], 255]
                    } else {
                        [bytes[2], bytes[1], bytes[0], bytes[3]]
                    });
                }
            }
            1 => {
                let selected = palette.ok_or(RasterIssue::PaletteMissing)?;
                for (index, slot) in table.iter_mut().enumerate().take(table_count) {
                    let at = info.header_size + index * 2;
                    let bytes = raw.get(at..at + 2).ok_or(RasterIssue::Unsupported)?;
                    let palette_index = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                    let color = selected
                        .get(palette_index)
                        .copied()
                        .ok_or(RasterIssue::PaletteMissing)?;
                    *slot = Some([color.red, color.green, color.blue, 255]);
                }
                strict_palette = true;
            }
            _ => {
                let selected = palette.ok_or(RasterIssue::PaletteMissing)?;
                for (index, slot) in table.iter_mut().enumerate() {
                    if let Some(color) = selected.get(index) {
                        *slot = Some([color.red, color.green, color.blue, 255]);
                    }
                }
                strict_palette = true;
            }
        }
        lookup = Some(table);
        pixel_start
    } else {
        if color_usage != 0 {
            return Err(RasterIssue::Unsupported);
        }
        let extra = if info.core {
            0
        } else {
            usize::try_from(info.colors_used)
                .map_err(|_| RasterIssue::Unsupported)?
                .checked_mul(4)
                .ok_or(RasterIssue::Unsupported)?
        };
        info.header_size
            .checked_add(extra)
            .ok_or(RasterIssue::Unsupported)?
    };
    let pixel_bytes = row_stride
        .checked_mul(rows)
        .ok_or(RasterIssue::Unsupported)?;
    let end = pixel_start
        .checked_add(pixel_bytes)
        .ok_or(RasterIssue::Unsupported)?;
    if end > raw.len() {
        return Err(RasterIssue::Unsupported);
    }
    let grid = PixelGrid {
        data: &raw[pixel_start..end],
        width,
        rows,
        bit_count,
        row_stride,
        top_down,
        lookup: lookup.as_deref(),
        strict_palette,
    };
    Ok(RasterImage::Rgba {
        width: info.width as u32,
        height: rows as u32,
        rgba: grid.decode()?,
    })
}

fn decode_bitmap16_rgba(
    width: i16,
    height: i16,
    planes: u8,
    bits: u8,
    pixels: &[u8],
    mono: [Color; 2],
    palette: Option<&[Color]>,
) -> Result<RasterImage, RasterIssue> {
    if width <= 0 || height <= 0 || planes != 1 {
        return Err(RasterIssue::Unsupported);
    }
    let width = width as usize;
    let rows = height as usize;
    let bit_count = usize::from(bits);
    if !matches!(bit_count, 1 | 4 | 8 | 16 | 24 | 32) {
        return Err(RasterIssue::Unsupported);
    }
    let row_bits = width
        .checked_mul(bit_count)
        .ok_or(RasterIssue::Unsupported)?;
    let row_stride = row_bits.checked_add(15).ok_or(RasterIssue::Unsupported)? / 16 * 2;
    let needed = row_stride
        .checked_mul(rows)
        .ok_or(RasterIssue::Unsupported)?;
    if needed > pixels.len() {
        return Err(RasterIssue::Unsupported);
    }
    let mut lookup: Option<Vec<Option<[u8; 4]>>> = None;
    if bit_count <= 8 {
        let mut table: Vec<Option<[u8; 4]>> = vec![None; 1usize << bit_count];
        if bit_count == 1 {
            table[0] = Some([mono[0].red, mono[0].green, mono[0].blue, 255]);
            table[1] = Some([mono[1].red, mono[1].green, mono[1].blue, 255]);
        } else {
            let selected = palette.ok_or(RasterIssue::PaletteMissing)?;
            for (index, slot) in table.iter_mut().enumerate() {
                if let Some(color) = selected.get(index) {
                    *slot = Some([color.red, color.green, color.blue, 255]);
                }
            }
        }
        lookup = Some(table);
    }
    let grid = PixelGrid {
        data: &pixels[..needed],
        width,
        rows,
        bit_count,
        row_stride,
        top_down: false,
        lookup: lookup.as_deref(),
        strict_palette: bit_count != 1,
    };
    Ok(RasterImage::Rgba {
        width: width as u32,
        height: rows as u32,
        rgba: grid.decode()?,
    })
}

fn raster_image_parts(image: RasterImage) -> Option<(Raster, i64, i64)> {
    match image {
        RasterImage::Rgba {
            width,
            height,
            rgba,
        } => {
            let png = raster::encode_png_rgba8(width, height, &rgba).ok()?;
            Some((
                Raster {
                    format: RasterFormat::Png,
                    payload: png,
                },
                i64::from(width),
                i64::from(height),
            ))
        }
        RasterImage::Raster(raster) => {
            let dimensions = match &raster.format {
                RasterFormat::Png => super::lower_raster::decode_png_rgba(&raster.payload)
                    .map(|(width, height, _)| (i64::from(width), i64::from(height)))
                    .unwrap_or((0, 0)),
                RasterFormat::Jpeg { .. } => (0, 0),
            };
            Some((raster, dimensions.0, dimensions.1))
        }
    }
}

fn raster_image_dims(image: &RasterImage) -> Option<(i64, i64)> {
    match image {
        RasterImage::Rgba { width, height, .. } => Some((i64::from(*width), i64::from(*height))),
        RasterImage::Raster(raster) => match &raster.format {
            RasterFormat::Png => super::lower_raster::decode_png_rgba(&raster.payload)
                .ok()
                .map(|(width, height, _)| (i64::from(width), i64::from(height))),
            RasterFormat::Jpeg { .. } => None,
        },
    }
}

fn colorref(value: u32) -> Color {
    Color::new(
        (value & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        ((value >> 16) & 0xff) as u8,
    )
}

fn font_value(font: &WireFont) -> FontValue {
    let end = font
        .face_name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(font.face_name.len());
    let face = if end == 0 {
        None
    } else {
        Some(cp1252_to_utf8(&font.face_name[..end]))
    };
    FontValue {
        face,
        height: i32::from(font.height),
        weight: i32::from(font.weight),
        italic: font.italic != 0,
        underline: font.underline != 0,
        strikeout: font.strike_out != 0,
        escapement: i32::from(font.escapement),
        charset: font.char_set,
    }
}

fn palette_value(palette: &WirePalette) -> PaletteValue {
    PaletteValue {
        entries: palette.entries.clone(),
    }
}

fn bounds_geometry(bounds: FittedBox) -> PathGeometry {
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    let left = bounds.x;
    let top = bounds.y;
    let right = bounds.right();
    let bottom = bounds.bottom();
    geometry.push(Segment::MoveTo { x: left, y: top });
    geometry.push(Segment::LineTo { x: right, y: top });
    geometry.push(Segment::LineTo {
        x: right,
        y: bottom,
    });
    geometry.push(Segment::LineTo { x: left, y: bottom });
    geometry.push(Segment::LineTo { x: left, y: top });
    geometry.push(Segment::Close);
    geometry
}

fn intersect_boxes(a: FittedBox, b: FittedBox) -> FittedBox {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    FittedBox {
        x: left,
        y: top,
        width: (right - left).max(0.0),
        height: (bottom - top).max(0.0),
    }
}

fn scaled_extent(current: i32, num: i16, denom: i16) -> Option<i32> {
    if denom == 0 {
        return None;
    }
    let value = i64::from(current) * i64::from(num) / i64::from(denom);
    Some(value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
}

fn is_known_function(function: u16) -> bool {
    matches!(
        function & 0xff,
        0x00 | 0x01
            | 0x02
            | 0x03
            | 0x04
            | 0x05
            | 0x06
            | 0x07
            | 0x08
            | 0x09
            | 0x0a
            | 0x0b
            | 0x0c
            | 0x0d
            | 0x0e
            | 0x0f
            | 0x10
            | 0x11
            | 0x12
            | 0x13
            | 0x14
            | 0x15
            | 0x16
            | 0x17
            | 0x18
            | 0x19
            | 0x1a
            | 0x1b
            | 0x1c
            | 0x1d
            | 0x1e
            | 0x1f
            | 0x20
            | 0x21
            | 0x22
            | 0x23
            | 0x24
            | 0x25
            | 0x26
            | 0x27
            | 0x28
            | 0x29
            | 0x2a
            | 0x2b
            | 0x2c
            | 0x2d
            | 0x2e
            | 0x30
            | 0x31
            | 0x32
            | 0x33
            | 0x34
            | 0x35
            | 0x36
            | 0x37
            | 0x38
            | 0x39
            | 0x40
            | 0x41
            | 0x42
            | 0x43
            | 0x48
            | 0x49
            | 0xf0
            | 0xf7
            | 0xf9
            | 0xfa
            | 0xfb
            | 0xfc
            | 0xff
    )
}

// ---------------------------------------------------------------------------
// Playback walk
// ---------------------------------------------------------------------------

impl Playback {
    fn finish(self, document: &wmf::Document) -> Result<(Drawing, LossReport), PlaybackFailure> {
        let Playback { items, loss, .. } = self;
        let (width, height, preamble) = if let Some(header) = document.placeable_header() {
            let width = f64::from(header.right) - f64::from(header.left);
            let height = f64::from(header.bottom) - f64::from(header.top);
            if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                return Err(PlaybackFailure::Dimension(format!(
                    "placeable bounds are degenerate: {width} x {height}"
                )));
            }
            (
                width,
                height,
                Preamble {
                    tx: -f64::from(header.left),
                    ty: -f64::from(header.top),
                },
            )
        } else {
            let Some(bounds) = content_bounds(&items) else {
                return Err(PlaybackFailure::Dimension(
                    "standard WMF has no placeable bounds and no drawn content".into(),
                ));
            };
            let width = (bounds.max_x - bounds.min_x).max(1.0);
            let height = (bounds.max_y - bounds.min_y).max(1.0);
            (
                width,
                height,
                Preamble {
                    tx: -bounds.min_x,
                    ty: -bounds.min_y,
                },
            )
        };
        Ok((
            Drawing {
                canvas: Canvas {
                    width,
                    height,
                    preamble,
                    degenerate_y_repair: false,
                    alias_namespace: false,
                    scale: 1,
                },
                items,
            },
            loss,
        ))
    }

    fn visit(&mut self, record: &wmf::Record) {
        let function = record.function();
        let Some(typed) = record.typed() else {
            if function & 0xff == 0 {
                return;
            }
            if is_known_function(function) {
                self.loss.push(
                    LOSS_RECORD_MALFORMED,
                    format!(
                        "malformed recognized record at offset {} (function 0x{function:04x}) was skipped",
                        record.offset()
                    ),
                );
            } else {
                self.loss.push(
                    LOSS_RECORD_UNSUPPORTED,
                    format!(
                        "unknown record at offset {} (function 0x{function:04x}) was skipped",
                        record.offset()
                    ),
                );
            }
            return;
        };
        match typed {
            TypedRecord::State(state) => self.visit_state(record, state),
            TypedRecord::Geometry(geometry) => self.visit_geometry(record, geometry),
            TypedRecord::Text(text) => self.visit_text(record, text),
            TypedRecord::Bitmap(bitmap) => self.visit_bitmap(record, bitmap),
            TypedRecord::Region(region) => self.visit_region(record, region),
            TypedRecord::Brush(brush) => self.visit_brush(record, brush),
            TypedRecord::Escape(_) => self.loss.push(
                LOSS_ESCAPE_UNSUPPORTED,
                format!(
                    "META_ESCAPE record at offset {} was not played",
                    record.offset()
                ),
            ),
        }
    }

    // --- coordinate system -------------------------------------------------

    fn scale_factors(&self) -> (f64, f64) {
        let dc = &self.dc;
        match dc.map_mode {
            2 => {
                let scale = self.units_per_inch * 0.1 / 25.4;
                (scale, -scale)
            }
            3 => {
                let scale = self.units_per_inch * 0.01 / 25.4;
                (scale, -scale)
            }
            4 => {
                let scale = self.units_per_inch * 0.01;
                (scale, -scale)
            }
            5 => {
                let scale = self.units_per_inch * 0.001;
                (scale, -scale)
            }
            6 => {
                let scale = self.units_per_inch / 1440.0;
                (scale, -scale)
            }
            7 => {
                let (sx, sy) = extents_ratio(dc);
                if sx == 0.0 || sy == 0.0 {
                    return (1.0, 1.0);
                }
                let magnitude = sx.abs().min(sy.abs());
                (magnitude.copysign(sx), magnitude.copysign(sy))
            }
            8 => {
                let (sx, sy) = extents_ratio(dc);
                (
                    if sx == 0.0 { 1.0 } else { sx },
                    if sy == 0.0 { 1.0 } else { sy },
                )
            }
            _ => (1.0, 1.0),
        }
    }

    fn sf_x(&self) -> f64 {
        self.scale_factors().0
    }

    fn sf_y(&self) -> f64 {
        self.scale_factors().1
    }

    fn map_x(&self, x: f64) -> f64 {
        let (sx, _) = self.scale_factors();
        (x - f64::from(self.dc.window_org.0)) * sx + f64::from(self.dc.viewport_org.0)
    }

    fn map_y(&self, y: f64) -> f64 {
        let (_, sy) = self.scale_factors();
        (y - f64::from(self.dc.window_org.1)) * sy + f64::from(self.dc.viewport_org.1)
    }

    fn mapped_box(&self, left: f64, top: f64, right: f64, bottom: f64) -> FittedBox {
        let x1 = self.map_x(left);
        let x2 = self.map_x(right);
        let y1 = self.map_y(top);
        let y2 = self.map_y(bottom);
        FittedBox {
            x: x1.min(x2),
            y: y1.min(y2),
            width: (x2 - x1).abs(),
            height: (y2 - y1).abs(),
        }
    }

    fn mapped_rect(&self, x: f64, y: f64, width: f64, height: f64) -> FittedBox {
        self.mapped_box(x, y, x + width, y + height)
    }

    // --- state records -----------------------------------------------------

    fn visit_state(&mut self, record: &wmf::Record, state: &StateRecord) {
        let offset = record.offset();
        match state {
            StateRecord::SaveDc => self.stack.push(self.dc.clone()),
            StateRecord::RestoreDc(saved) => self.restore_dc(*saved, offset),
            StateRecord::SelectObject(index) => self.select_object(*index, offset),
            StateRecord::DeleteObject(index) => {
                if self.objects.remove(index).is_none() {
                    self.loss.push(
                        LOSS_OBJECT_INVALID,
                        format!("DeleteObject at offset {offset} references missing object {index}"),
                    );
                }
            }
            StateRecord::SelectPalette(index) => match self.objects.get(index) {
                Some(Object::Palette(palette)) => {
                    self.dc.palette = Some(palette.clone());
                    self.dc.selected_palette = Some(*index);
                }
                _ => self.loss.push(
                    LOSS_OBJECT_INVALID,
                    format!(
                        "SelectPalette at offset {offset} references missing or non-palette object {index}"
                    ),
                ),
            },
            StateRecord::SelectClipRegion(index) => self.select_clip_region(*index, offset),
            StateRecord::CreatePenIndirect(pen) => {
                let kind = pen.style & 0x000f;
                if !matches!(kind, 0..=6) {
                    self.loss.push(
                        LOSS_PEN_STYLE_UNSUPPORTED,
                        format!(
                            "pen at offset {offset} uses style 0x{:04x}; played as a solid pen",
                            pen.style
                        ),
                    );
                }
                let value = PenValue {
                    style: pen.style,
                    width_x: pen.width_x,
                    color: colorref(pen.color),
                };
                self.store_object(record, Object::Pen(value));
            }
            StateRecord::CreateBrushIndirect(brush) => {
                let value = match brush.style {
                    0 => BrushValue::Solid(colorref(brush.color)),
                    1 => BrushValue::Null,
                    2 => BrushValue::Hatch {
                        color: colorref(brush.color),
                        hatch: brush.hatch,
                    },
                    other => {
                        self.loss.push(
                            LOSS_BRUSH_STYLE_UNSUPPORTED,
                            format!(
                                "CreateBrushIndirect at offset {offset} uses style {other}; played as a solid brush"
                            ),
                        );
                        BrushValue::Solid(colorref(brush.color))
                    }
                };
                self.store_object(record, Object::Brush(value));
            }
            StateRecord::CreateFontIndirect(font) => {
                self.store_object(record, Object::Font(font_value(font)));
            }
            StateRecord::CreatePalette(palette) => {
                self.store_object(record, Object::Palette(palette_value(palette)));
            }
            StateRecord::SetPalEntries(palette) => self.set_palette_entries(palette, offset),
            StateRecord::AnimatePalette(palette) => self.animate_palette(palette, offset),
            StateRecord::RealizePalette => {}
            StateRecord::ResizePalette(count) => self.resize_palette(*count, offset),
            StateRecord::SetBkColor(color) => self.dc.bk_color = colorref(*color),
            StateRecord::SetBkMode(mode) => self.dc.bk_mode = u32::from(*mode),
            StateRecord::SetMapMode(mode) => {
                let mode = u32::from(*mode);
                if !(1..=8).contains(&mode) {
                    self.loss.push(
                        LOSS_MAP_MODE_UNSUPPORTED,
                        format!(
                            "SetMapMode at offset {offset} uses unknown mode {mode}; played as MM_TEXT"
                        ),
                    );
                }
                self.dc.map_mode = mode;
            }
            StateRecord::SetMapperFlags(_) => {}
            StateRecord::SetPolyFillMode(mode) => {
                self.dc.poly_fill_mode = u32::from(*mode);
                if *mode != 1 {
                    self.loss.push(
                        LOSS_POLY_FILL_MODE_UNSUPPORTED,
                        format!(
                            "SetPolyFillMode at offset {offset} selects mode {mode}; fills are played as alternate"
                        ),
                    );
                }
            }
            StateRecord::SetRelAbs => {}
            StateRecord::SetRop2(rop) => {
                if *rop != R2_COPYPEN {
                    self.loss.push(
                        LOSS_ROP2_UNSUPPORTED,
                        format!(
                            "SetRop2 at offset {offset} selects mix mode 0x{rop:04x}; paints are played as copy"
                        ),
                    );
                }
            }
            StateRecord::SetStretchBltMode(_) => {}
            StateRecord::SetTextAlign(align) => self.dc.text_align = u32::from(*align),
            StateRecord::SetTextCharExtra(extra) => {
                if *extra != 0 {
                    self.loss.push(
                        LOSS_TEXT_SPACING,
                        format!(
                            "SetTextCharExtra at offset {offset} adds {extra} units per character; spacing is ignored"
                        ),
                    );
                }
            }
            StateRecord::SetTextColor(color) => self.dc.text_color = colorref(*color),
            StateRecord::SetTextJustification {
                break_count,
                break_extra,
            } => {
                if *break_count != 0 || *break_extra != 0 {
                    self.loss.push(
                        LOSS_TEXT_SPACING,
                        format!(
                            "SetTextJustification at offset {offset} adds {break_extra} per break across {break_count} breaks; justification is ignored"
                        ),
                    );
                }
            }
            StateRecord::SetLayout { layout, .. } => {
                if *layout != 0 {
                    self.loss.push(
                        LOSS_LAYOUT_UNSUPPORTED,
                        format!(
                            "SetLayout at offset {offset} selects layout {layout}; played left-to-right"
                        ),
                    );
                }
            }
        }
    }

    fn restore_dc(&mut self, saved: i16, offset: usize) {
        let saved = i32::from(saved);
        let index = if saved < 0 {
            self.stack.len() as i64 + i64::from(saved)
        } else if saved > 0 {
            i64::from(saved) - 1
        } else {
            -1
        };
        if index >= 0 && (index as usize) < self.stack.len() {
            self.dc = self.stack[index as usize].clone();
        } else {
            self.loss.push(
                LOSS_RESTORE_DC_INVALID,
                format!("RestoreDC({saved}) at offset {offset} has no saved state"),
            );
        }
    }

    fn store_object(&mut self, record: &wmf::Record, object: Object) {
        match record.object_index() {
            Some(index) => {
                self.objects.insert(index, object);
            }
            None => self.loss.push(
                LOSS_OBJECT_TABLE_FULL,
                format!(
                    "object creator at offset {} found no free object-table slot",
                    record.offset()
                ),
            ),
        }
    }

    fn select_object(&mut self, index: u16, offset: usize) {
        if index & 0x8000 != 0 {
            self.apply_stock_object(index & 0x7fff, offset);
            return;
        }
        match self.objects.get(&index).cloned() {
            Some(Object::Pen(pen)) => self.dc.pen = pen,
            Some(Object::Brush(brush)) => self.dc.brush = brush,
            Some(Object::Font(font)) => self.dc.font = font,
            Some(Object::Palette(_)) | Some(Object::Region(_)) => self.loss.push(
                LOSS_OBJECT_INVALID,
                format!(
                    "SelectObject at offset {offset} selects object {index}, which is not a pen, brush, or font"
                ),
            ),
            None => self.loss.push(
                LOSS_OBJECT_INVALID,
                format!("SelectObject at offset {offset} references missing object {index}"),
            ),
        }
    }

    fn apply_stock_object(&mut self, index: u16, offset: usize) {
        match index {
            0 => self.dc.brush = BrushValue::Solid(Color::white()),
            1 => self.dc.brush = BrushValue::Solid(Color::new(0xC0, 0xC0, 0xC0)),
            2 => self.dc.brush = BrushValue::Solid(Color::new(0x80, 0x80, 0x80)),
            3 => self.dc.brush = BrushValue::Solid(Color::new(0x40, 0x40, 0x40)),
            4 => self.dc.brush = BrushValue::Solid(Color::black()),
            5 => self.dc.brush = BrushValue::Null,
            6 => {
                self.dc.pen = PenValue {
                    style: 0,
                    width_x: 1,
                    color: Color::white(),
                }
            }
            7 => {
                self.dc.pen = PenValue {
                    style: 0,
                    width_x: 1,
                    color: Color::black(),
                }
            }
            8 => {
                self.dc.pen = PenValue {
                    style: 5,
                    width_x: 1,
                    color: Color::black(),
                }
            }
            _ => self.loss.push(
                LOSS_STOCK_OBJECT_UNKNOWN,
                format!("SelectObject at offset {offset} names unknown stock object {index}"),
            ),
        }
    }

    fn select_clip_region(&mut self, index: u16, offset: usize) {
        let Some(region) = self.region_object(index, offset, "SelectClipRegion") else {
            return;
        };
        let geometry = self.region_geometry(&region);
        let bounds = self.region_bounds_box(&region);
        let id = self.rand.next();
        let shape = if geometry.segments.is_empty() {
            ClipShape::Bounds(bounds_geometry(bounds))
        } else {
            ClipShape::Path(geometry)
        };
        self.items.push(Item::DefineClip(ClipDef { id, shape }));
        self.dc.clip = Some(ClipValue { id, bounds });
    }

    fn set_palette_entries(&mut self, palette: &WirePalette, offset: usize) {
        let Some(index) = self.dc.selected_palette else {
            self.loss.push(
                LOSS_PALETTE_NOT_SELECTED,
                format!("SetPalEntries at offset {offset} has no selected palette"),
            );
            return;
        };
        let start = usize::from(palette.start);
        let Some(Object::Palette(selected)) = self.objects.get_mut(&index) else {
            self.loss.push(
                LOSS_OBJECT_INVALID,
                format!(
                    "SetPalEntries at offset {offset} selects a palette that is no longer in the object table"
                ),
            );
            return;
        };
        for (slot, entry) in palette.entries.iter().enumerate() {
            if let Some(target) = selected.entries.get_mut(start + slot) {
                *target = *entry;
            }
        }
        let updated = selected.clone();
        self.dc.palette = Some(updated);
    }

    fn animate_palette(&mut self, palette: &WirePalette, offset: usize) {
        let Some(index) = self.dc.selected_palette else {
            self.loss.push(
                LOSS_PALETTE_NOT_SELECTED,
                format!("AnimatePalette at offset {offset} has no selected palette"),
            );
            return;
        };
        let start = usize::from(palette.start);
        let Some(Object::Palette(selected)) = self.objects.get_mut(&index) else {
            self.loss.push(
                LOSS_OBJECT_INVALID,
                format!(
                    "AnimatePalette at offset {offset} selects a palette that is no longer in the object table"
                ),
            );
            return;
        };
        let mut changed = false;
        for (slot, entry) in palette.entries.iter().enumerate() {
            if let Some(target) = selected.entries.get_mut(start + slot) {
                if target.flags & 0x01 != 0 {
                    *target = *entry;
                    changed = true;
                }
            }
        }
        if changed {
            let updated = selected.clone();
            self.dc.palette = Some(updated);
        }
    }

    fn resize_palette(&mut self, count: u16, offset: usize) {
        let Some(index) = self.dc.selected_palette else {
            self.loss.push(
                LOSS_PALETTE_NOT_SELECTED,
                format!("ResizePalette at offset {offset} has no selected palette"),
            );
            return;
        };
        let count = usize::from(count);
        let Some(Object::Palette(selected)) = self.objects.get_mut(&index) else {
            self.loss.push(
                LOSS_OBJECT_INVALID,
                format!(
                    "ResizePalette at offset {offset} selects a palette that is no longer in the object table"
                ),
            );
            return;
        };
        selected.entries.resize(
            count,
            PaletteEntry {
                red: 0,
                green: 0,
                blue: 0,
                flags: 0,
            },
        );
        let updated = selected.clone();
        self.dc.palette = Some(updated);
    }

    // --- paint resolution --------------------------------------------------

    fn clip_id(&self) -> Option<u32> {
        self.dc.clip.as_ref().map(|clip| clip.id)
    }

    fn current_palette(&self) -> Option<Vec<Color>> {
        self.dc.palette.as_ref().map(PaletteValue::colors)
    }

    fn fill_now(&mut self) -> Fill {
        let brush = self.dc.brush.clone();
        self.fill_for_brush(brush)
    }

    fn fill_for_brush(&mut self, brush: BrushValue) -> Fill {
        match brush {
            BrushValue::Solid(color) => Fill::solid(color),
            BrushValue::Null => Fill::none(),
            BrushValue::Hatch { color, hatch } => {
                self.hatch_counter = self.hatch_counter.saturating_add(1);
                let id = format!("hatch-{}", self.hatch_counter);
                let background = if self.dc.bk_mode == 2 {
                    Some(self.dc.bk_color)
                } else {
                    None
                };
                self.items.push(Item::DefineHatchPattern(HatchPatternDef {
                    id: id.clone(),
                    style: hatch_style_of(u32::from(hatch)),
                    foreground: color,
                    background,
                }));
                Fill {
                    style: FillStyle::HatchRef { id },
                    opacity: 1.0,
                }
            }
            BrushValue::Pattern { reference } => Fill {
                style: FillStyle::PatternRef { id: reference },
                opacity: 1.0,
            },
        }
    }

    fn stroke_now(&self) -> Option<Stroke> {
        let pen = &self.dc.pen;
        let kind = pen.style & 0x000f;
        if kind == 5 {
            return None;
        }
        let scale = self.sf_x().abs();
        let mut unit = if pen.width_x <= 0 {
            1.0
        } else {
            f64::from(pen.width_x) * scale
        };
        if !unit.is_finite() || unit <= 0.0 {
            unit = 1.0;
        }
        let width = if unit < 1.0 {
            Width::OnePixel
        } else {
            Width::Scaled(unit)
        };
        let dash = match kind {
            1 => Some(Dash(vec![unit * 5.0, unit * 5.0])),
            2 => Some(Dash(vec![unit, unit])),
            3 => Some(Dash(vec![unit * 5.0, unit * 5.0, unit, unit * 5.0])),
            4 => Some(Dash(vec![
                unit * 5.0,
                unit * 5.0,
                unit,
                unit,
                unit,
                unit * 5.0,
            ])),
            _ => None,
        };
        let cap = match pen.style & 0x0f00 {
            0x0100 => Some(LineCap::Square),
            0x0200 => Some(LineCap::Butt),
            _ => Some(LineCap::Round),
        };
        let join = match pen.style & 0xf000 {
            0x1000 => Some(LineJoin::Bevel),
            0x2000 => Some(LineJoin::Miter { limit: 10.0 }),
            _ => Some(LineJoin::Round),
        };
        Some(Stroke::Solid {
            color: pen.color,
            width,
            dash,
            cap,
            join,
            opacity: 1.0,
        })
    }

    fn paint_filled(&mut self) -> PathPaint {
        let fill = self.fill_now();
        let stroke = self.stroke_now();
        let clip = self.clip_id();
        PathPaint {
            fill: Some(fill),
            stroke,
            clip,
            ..Default::default()
        }
    }

    fn paint_stroked(&self) -> PathPaint {
        let stroke = self.stroke_now();
        PathPaint {
            fill: None,
            stroke,
            clip: self.clip_id(),
            ..Default::default()
        }
    }

    fn push_shape(&mut self, kind: ShapeKind, paint: PathPaint) {
        self.items.push(Item::Draw(Draw {
            body: DrawBody::Shape(ShapeDraw { kind }),
            paint,
            arrangement: Arrangement::RegionFillFirst,
            ..Default::default()
        }));
    }

    fn push_path_item(
        &mut self,
        geometry: PathGeometry,
        arrangement: Arrangement,
        paint: PathPaint,
    ) {
        self.items.push(Item::Draw(Draw {
            body: DrawBody::Path(PathDraw {
                geometry,
                program: None,
            }),
            paint,
            arrangement,
            ..Default::default()
        }));
    }

    // --- geometry records --------------------------------------------------

    fn visit_geometry(&mut self, record: &wmf::Record, geometry: &GeometryRecord) {
        let offset = record.offset();
        match geometry {
            GeometryRecord::MoveTo { x, y } => {
                self.current = (f64::from(*x), f64::from(*y));
            }
            GeometryRecord::LineTo { x, y } => self.line_to(*x, *y),
            GeometryRecord::SetWindowOrg { x, y } => {
                self.dc.window_org = (i32::from(*x), i32::from(*y));
            }
            GeometryRecord::SetWindowExt { x, y } => {
                self.dc.window_ext = (i32::from(*x), i32::from(*y));
            }
            GeometryRecord::SetViewportOrg { x, y } => {
                self.dc.viewport_org = (i32::from(*x), i32::from(*y));
            }
            GeometryRecord::SetViewportExt { x, y } => {
                self.dc.viewport_ext = (i32::from(*x), i32::from(*y));
            }
            GeometryRecord::OffsetWindowOrg { x, y } => {
                self.dc.window_org.0 = self.dc.window_org.0.saturating_add(i32::from(*x));
                self.dc.window_org.1 = self.dc.window_org.1.saturating_add(i32::from(*y));
            }
            GeometryRecord::OffsetViewportOrg { x, y } => {
                self.dc.viewport_org.0 = self.dc.viewport_org.0.saturating_add(i32::from(*x));
                self.dc.viewport_org.1 = self.dc.viewport_org.1.saturating_add(i32::from(*y));
            }
            GeometryRecord::OffsetClipRgn { x, y } => self.offset_clip(*x, *y),
            GeometryRecord::ScaleWindowExt {
                y_denom,
                y_num,
                x_denom,
                x_num,
            } => match (
                scaled_extent(self.dc.window_ext.0, *x_num, *x_denom),
                scaled_extent(self.dc.window_ext.1, *y_num, *y_denom),
            ) {
                (Some(x), Some(y)) => self.dc.window_ext = (x, y),
                _ => self.loss.push(
                    LOSS_SCALE_EXTENT_INVALID,
                    format!("ScaleWindowExt at offset {offset} has a zero denominator"),
                ),
            },
            GeometryRecord::ScaleViewportExt {
                y_denom,
                y_num,
                x_denom,
                x_num,
            } => match (
                scaled_extent(self.dc.viewport_ext.0, *x_num, *x_denom),
                scaled_extent(self.dc.viewport_ext.1, *y_num, *y_denom),
            ) {
                (Some(x), Some(y)) => self.dc.viewport_ext = (x, y),
                _ => self.loss.push(
                    LOSS_SCALE_EXTENT_INVALID,
                    format!("ScaleViewportExt at offset {offset} has a zero denominator"),
                ),
            },
            GeometryRecord::ExcludeClipRect { .. } => self.loss.push(
                LOSS_CLIP_EXCLUDE_UNSUPPORTED,
                format!(
                    "ExcludeClipRect at offset {offset} cannot be expressed as a clip shape; the clip is unchanged"
                ),
            ),
            GeometryRecord::IntersectClipRect {
                bottom,
                right,
                top,
                left,
            } => self.intersect_clip(*left, *top, *right, *bottom),
            GeometryRecord::Ellipse {
                bottom,
                right,
                top,
                left,
            } => self.ellipse(*left, *top, *right, *bottom),
            GeometryRecord::Rectangle {
                bottom,
                right,
                top,
                left,
            } => self.rectangle(*left, *top, *right, *bottom),
            GeometryRecord::RoundRect {
                ellipse_height,
                ellipse_width,
                bottom,
                right,
                top,
                left,
            } => self.round_rect(*left, *top, *right, *bottom, *ellipse_width, *ellipse_height),
            GeometryRecord::Arc {
                y_end,
                x_end,
                y_start,
                x_start,
                bottom,
                right,
                top,
                left,
            } => self.arc(
                (
                    f64::from(*left),
                    f64::from(*top),
                    f64::from(*right),
                    f64::from(*bottom),
                ),
                (f64::from(*x_start), f64::from(*y_start)),
                (f64::from(*x_end), f64::from(*y_end)),
                ArcKind::Arc,
            ),
            GeometryRecord::Pie {
                y_end,
                x_end,
                y_start,
                x_start,
                bottom,
                right,
                top,
                left,
            } => self.arc(
                (
                    f64::from(*left),
                    f64::from(*top),
                    f64::from(*right),
                    f64::from(*bottom),
                ),
                (f64::from(*x_start), f64::from(*y_start)),
                (f64::from(*x_end), f64::from(*y_end)),
                ArcKind::Pie,
            ),
            GeometryRecord::Chord {
                y_end,
                x_end,
                y_start,
                x_start,
                bottom,
                right,
                top,
                left,
            } => self.arc(
                (
                    f64::from(*left),
                    f64::from(*top),
                    f64::from(*right),
                    f64::from(*bottom),
                ),
                (f64::from(*x_start), f64::from(*y_start)),
                (f64::from(*x_end), f64::from(*y_end)),
                ArcKind::Chord,
            ),
            GeometryRecord::FloodFill { .. } | GeometryRecord::ExtFloodFill { .. } => {
                self.loss.push(
                    LOSS_FLOOD_FILL_UNSUPPORTED,
                    format!(
                        "flood fill at offset {offset} needs a source surface and is not played"
                    ),
                );
            }
            GeometryRecord::SetPixel { color, y, x } => self.set_pixel(*x, *y, *color),
            GeometryRecord::PatBlt {
                raster_operation,
                height,
                width,
                y_left,
                x_left,
            } => self.pat_blt(
                *raster_operation,
                *x_left,
                *y_left,
                *width,
                *height,
                offset,
            ),
            GeometryRecord::Polygon { points } => self.polygon(points),
            GeometryRecord::Polyline { points } => self.polyline(points),
            GeometryRecord::PolyPolygon {
                poly_counts,
                points,
            } => self.poly_polygon(poly_counts, points),
        }
    }

    fn line_to(&mut self, x: i16, y: i16) {
        let from = (self.map_x(self.current.0), self.map_y(self.current.1));
        let to = (self.map_x(f64::from(x)), self.map_y(f64::from(y)));
        self.current = (f64::from(x), f64::from(y));
        let Some(stroke) = self.stroke_now() else {
            return;
        };
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo {
            x: from.0,
            y: from.1,
        });
        geometry.push(Segment::LineTo { x: to.0, y: to.1 });
        let paint = PathPaint {
            fill: None,
            stroke: Some(stroke),
            clip: self.clip_id(),
            ..Default::default()
        };
        self.push_path_item(
            geometry,
            Arrangement::ContourOpen {
                leading_fill_space: true,
            },
            paint,
        );
    }

    fn rectangle(&mut self, left: i16, top: i16, right: i16, bottom: i16) {
        let bounds = self.mapped_box(
            f64::from(left),
            f64::from(top),
            f64::from(right),
            f64::from(bottom),
        );
        let paint = self.paint_filled();
        self.push_shape(
            ShapeKind::Rect {
                x: bounds.x,
                y: bounds.y,
                width: bounds.width,
                height: bounds.height,
            },
            paint,
        );
    }

    fn round_rect(
        &mut self,
        left: i16,
        top: i16,
        right: i16,
        bottom: i16,
        ellipse_width: i16,
        ellipse_height: i16,
    ) {
        let bounds = self.mapped_box(
            f64::from(left),
            f64::from(top),
            f64::from(right),
            f64::from(bottom),
        );
        let rx = f64::from(ellipse_width).abs() * self.sf_x().abs() / 2.0;
        let ry = f64::from(ellipse_height).abs() * self.sf_y().abs() / 2.0;
        let paint = self.paint_filled();
        self.push_shape(
            ShapeKind::RoundedRect {
                x: bounds.x,
                y: bounds.y,
                width: bounds.width,
                height: bounds.height,
                rx,
                ry,
            },
            paint,
        );
    }

    fn ellipse(&mut self, left: i16, top: i16, right: i16, bottom: i16) {
        let bounds = self.mapped_box(
            f64::from(left),
            f64::from(top),
            f64::from(right),
            f64::from(bottom),
        );
        let paint = self.paint_filled();
        self.push_shape(
            ShapeKind::Ellipse {
                cx: bounds.x + bounds.width / 2.0,
                cy: bounds.y + bounds.height / 2.0,
                rx: bounds.width / 2.0,
                ry: bounds.height / 2.0,
            },
            paint,
        );
    }

    fn arc(
        &mut self,
        bounds: (f64, f64, f64, f64),
        start: (f64, f64),
        end: (f64, f64),
        kind: ArcKind,
    ) {
        let (left, top, right, bottom) = bounds;
        let radii_x = ((right - left) / 2.0).trunc();
        let radii_y = ((bottom - top) / 2.0).trunc();
        if radii_x == 0.0 || radii_y == 0.0 {
            return;
        }
        let start_pt = ellipse_radial(start, bounds, radii_x, radii_y);
        let end_pt = ellipse_radial(end, bounds, radii_x, radii_y);
        let sx = self.map_x(start_pt.0);
        let sy = self.map_y(start_pt.1);
        let ex = self.map_x(end_pt.0);
        let ey = self.map_y(end_pt.1);
        let rx = (radii_x * self.sf_x()).abs();
        let ry = (radii_y * self.sf_y()).abs();
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo { x: sx, y: sy });
        geometry.push(Segment::ArcTo {
            rx,
            ry,
            rotation: 0.0,
            large: false,
            sweep: false,
            x: ex,
            y: ey,
        });
        match kind {
            ArcKind::Arc => {
                let paint = self.paint_stroked();
                if paint.stroke.is_none() {
                    return;
                }
                self.push_path_item(
                    geometry,
                    Arrangement::ContourOpen {
                        leading_fill_space: true,
                    },
                    paint,
                );
            }
            ArcKind::Chord => {
                geometry.push(Segment::Close);
                let paint = self.paint_filled();
                self.push_path_item(geometry, Arrangement::FormClosed, paint);
            }
            ArcKind::Pie => {
                let cx = self.map_x(((right + left) / 2.0).floor());
                let cy = self.map_y(((bottom + top) / 2.0).floor());
                geometry.push(Segment::LineTo { x: cx, y: cy });
                geometry.push(Segment::Close);
                let paint = self.paint_filled();
                self.push_path_item(geometry, Arrangement::FormClosed, paint);
            }
        }
    }

    fn polygon(&mut self, points: &[Point]) {
        let Some(geometry) = self.ring_geometry(points, true) else {
            return;
        };
        let paint = self.paint_filled();
        self.push_path_item(geometry, Arrangement::RegionStrokeFirst, paint);
    }

    fn polyline(&mut self, points: &[Point]) {
        let Some(geometry) = self.ring_geometry(points, false) else {
            return;
        };
        let paint = self.paint_stroked();
        if paint.stroke.is_none() {
            return;
        }
        self.push_path_item(
            geometry,
            Arrangement::ContourOpen {
                leading_fill_space: false,
            },
            paint,
        );
    }

    fn ring_geometry(&self, points: &[Point], closed: bool) -> Option<PathGeometry> {
        let first = points.first()?;
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo {
            x: self.map_x(f64::from(first.x)),
            y: self.map_y(f64::from(first.y)),
        });
        for point in &points[1..] {
            geometry.push(Segment::LineTo {
                x: self.map_x(f64::from(point.x)),
                y: self.map_y(f64::from(point.y)),
            });
        }
        if closed {
            geometry.push(Segment::Close);
        }
        Some(geometry)
    }

    fn poly_polygon(&mut self, counts: &[u16], points: &[Point]) {
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        let mut offset = 0usize;
        let mut complete = true;
        for count in counts {
            let count = usize::from(*count);
            let Some(end) = offset.checked_add(count) else {
                complete = false;
                break;
            };
            if end > points.len() {
                self.loss.push(
                    LOSS_POLY_INVALID,
                    format!(
                        "PolyPolygon counts exceed the {} points supplied",
                        points.len()
                    ),
                );
                complete = false;
                break;
            }
            let sub = &points[offset..end];
            offset = end;
            if sub.is_empty() {
                continue;
            }
            geometry.push(Segment::MoveTo {
                x: self.map_x(f64::from(sub[0].x)),
                y: self.map_y(f64::from(sub[0].y)),
            });
            for point in &sub[1..] {
                geometry.push(Segment::LineTo {
                    x: self.map_x(f64::from(point.x)),
                    y: self.map_y(f64::from(point.y)),
                });
            }
            geometry.push(Segment::Close);
        }
        if complete && offset != points.len() {
            self.loss.push(
                LOSS_POLY_INVALID,
                format!(
                    "PolyPolygon counts cover {offset} of {} points",
                    points.len()
                ),
            );
        }
        if geometry.segments.is_empty() {
            return;
        }
        let paint = self.paint_filled();
        self.push_path_item(geometry, Arrangement::RegionFillFirst, paint);
    }

    fn set_pixel(&mut self, x: i16, y: i16, color: u32) {
        let px = self.map_x(f64::from(x));
        let py = self.map_y(f64::from(y));
        let paint = PathPaint {
            fill: Some(Fill::solid(colorref(color))),
            stroke: None,
            clip: self.clip_id(),
            ..Default::default()
        };
        self.push_shape(
            ShapeKind::Rect {
                x: px,
                y: py,
                width: 1.0,
                height: 1.0,
            },
            paint,
        );
    }

    fn pat_blt(
        &mut self,
        raster_operation: u32,
        x_left: i16,
        y_left: i16,
        width: i16,
        height: i16,
        offset: usize,
    ) {
        let destination = self.mapped_rect(
            f64::from(x_left),
            f64::from(y_left),
            f64::from(width),
            f64::from(height),
        );
        let paint = match raster_operation {
            PATCOPY => {
                let fill = self.fill_now();
                PathPaint {
                    fill: Some(fill),
                    stroke: None,
                    clip: self.clip_id(),
                    ..Default::default()
                }
            }
            BLACKNESS => PathPaint {
                fill: Some(Fill::solid(Color::black())),
                stroke: None,
                clip: self.clip_id(),
                ..Default::default()
            },
            WHITENESS => PathPaint {
                fill: Some(Fill::solid(Color::white())),
                stroke: None,
                clip: self.clip_id(),
                ..Default::default()
            },
            other => {
                self.loss.push(
                    LOSS_RASTER_OP_UNSUPPORTED,
                    format!(
                        "PatBlt at offset {offset} uses raster operation 0x{other:08x}, which is not represented"
                    ),
                );
                return;
            }
        };
        self.push_shape(
            ShapeKind::Rect {
                x: destination.x,
                y: destination.y,
                width: destination.width,
                height: destination.height,
            },
            paint,
        );
    }

    // --- clipping ----------------------------------------------------------

    fn define_bounds_clip(&mut self, bounds: FittedBox) -> u32 {
        let id = self.rand.next();
        self.items.push(Item::DefineClip(ClipDef {
            id,
            shape: ClipShape::Bounds(bounds_geometry(bounds)),
        }));
        id
    }

    fn intersect_clip(&mut self, left: i16, top: i16, right: i16, bottom: i16) {
        let bounds = self.mapped_box(
            f64::from(left),
            f64::from(top),
            f64::from(right),
            f64::from(bottom),
        );
        let fitted = match self.dc.clip {
            Some(clip) => intersect_boxes(clip.bounds, bounds),
            None => bounds,
        };
        let id = self.define_bounds_clip(fitted);
        self.dc.clip = Some(ClipValue { id, bounds: fitted });
    }

    fn offset_clip(&mut self, x: i16, y: i16) {
        let Some(clip) = self.dc.clip else {
            return;
        };
        let dx = f64::from(x) * self.sf_x();
        let dy = f64::from(y) * self.sf_y();
        let moved = FittedBox {
            x: clip.bounds.x + dx,
            y: clip.bounds.y + dy,
            width: clip.bounds.width,
            height: clip.bounds.height,
        };
        let id = self.define_bounds_clip(moved);
        self.dc.clip = Some(ClipValue { id, bounds: moved });
    }

    // --- regions -----------------------------------------------------------

    fn region_object(&mut self, index: u16, offset: usize, what: &str) -> Option<Region> {
        match self.objects.get(&index) {
            Some(Object::Region(region)) => Some(region.clone()),
            _ => {
                self.loss.push(
                    LOSS_OBJECT_INVALID,
                    format!("{what} at offset {offset} references missing region object {index}"),
                );
                None
            }
        }
    }

    fn brush_from_index(&self, index: u16) -> Option<BrushValue> {
        if index & 0x8000 != 0 {
            return match index & 0x7fff {
                0 => Some(BrushValue::Solid(Color::white())),
                1 => Some(BrushValue::Solid(Color::new(0xC0, 0xC0, 0xC0))),
                2 => Some(BrushValue::Solid(Color::new(0x80, 0x80, 0x80))),
                3 => Some(BrushValue::Solid(Color::new(0x40, 0x40, 0x40))),
                4 => Some(BrushValue::Solid(Color::black())),
                5 => Some(BrushValue::Null),
                _ => None,
            };
        }
        match self.objects.get(&index) {
            Some(Object::Brush(brush)) => Some(brush.clone()),
            _ => None,
        }
    }

    fn region_geometry(&self, region: &Region) -> PathGeometry {
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        for scan in &region.scans {
            for line in &scan.lines {
                let x1 = self.map_x(f64::from(line.left));
                let x2 = self.map_x(f64::from(line.right));
                let y1 = self.map_y(f64::from(scan.top));
                let y2 = self.map_y(f64::from(scan.bottom));
                let left = x1.min(x2);
                let right = x1.max(x2);
                let top = y1.min(y2);
                let bottom = y1.max(y2);
                if right <= left || bottom <= top {
                    continue;
                }
                geometry.push(Segment::MoveTo { x: left, y: top });
                geometry.push(Segment::LineTo { x: right, y: top });
                geometry.push(Segment::LineTo {
                    x: right,
                    y: bottom,
                });
                geometry.push(Segment::LineTo { x: left, y: bottom });
                geometry.push(Segment::Close);
            }
        }
        geometry
    }

    fn region_bounds_box(&self, region: &Region) -> FittedBox {
        let bounds = region.bounds;
        self.mapped_box(
            f64::from(bounds.left),
            f64::from(bounds.top),
            f64::from(bounds.right),
            f64::from(bounds.bottom),
        )
    }

    fn emit_region_fill(&mut self, region: &Region, fill: Fill) {
        let geometry = self.region_geometry(region);
        let paint = PathPaint {
            fill: Some(fill),
            stroke: None,
            clip: self.clip_id(),
            ..Default::default()
        };
        if geometry.segments.is_empty() {
            let bounds = self.region_bounds_box(region);
            self.push_shape(
                ShapeKind::Rect {
                    x: bounds.x,
                    y: bounds.y,
                    width: bounds.width,
                    height: bounds.height,
                },
                paint,
            );
        } else {
            self.push_path_item(geometry, Arrangement::RegionFillFirst, paint);
        }
    }

    fn visit_region(&mut self, record: &wmf::Record, region: &RegionRecord) {
        let offset = record.offset();
        match region {
            RegionRecord::CreateRegion(value) => {
                self.store_object(record, Object::Region(value.clone()));
            }
            RegionRecord::FillRegion { region, brush } => {
                let Some(value) = self.region_object(*region, offset, "FillRegion") else {
                    return;
                };
                let Some(brush) = self.brush_from_index(*brush) else {
                    self.loss.push(
                        LOSS_OBJECT_INVALID,
                        format!(
                            "FillRegion at offset {offset} references missing brush object {brush}"
                        ),
                    );
                    return;
                };
                let fill = self.fill_for_brush(brush);
                self.emit_region_fill(&value, fill);
            }
            RegionRecord::FrameRegion {
                region,
                brush,
                height,
                width,
            } => {
                let Some(value) = self.region_object(*region, offset, "FrameRegion") else {
                    return;
                };
                let Some(brush) = self.brush_from_index(*brush) else {
                    self.loss.push(
                        LOSS_OBJECT_INVALID,
                        format!(
                            "FrameRegion at offset {offset} references missing brush object {brush}"
                        ),
                    );
                    return;
                };
                let BrushValue::Solid(color) = brush else {
                    self.loss.push(
                        LOSS_REGION_FRAME_UNSUPPORTED,
                        format!(
                            "FrameRegion at offset {offset} uses a brush that is not solid; no frame is drawn"
                        ),
                    );
                    return;
                };
                let geometry = self.region_geometry(&value);
                if geometry.segments.is_empty() {
                    return;
                }
                let thickness = (f64::from(*width).abs() * self.sf_x().abs())
                    .max(f64::from(*height).abs() * self.sf_y().abs())
                    .max(1.0);
                let stroke = Stroke::Solid {
                    color,
                    width: Width::Scaled(thickness),
                    dash: None,
                    cap: Some(LineCap::Round),
                    join: Some(LineJoin::Round),
                    opacity: 1.0,
                };
                let paint = PathPaint {
                    fill: None,
                    stroke: Some(stroke),
                    clip: self.clip_id(),
                    ..Default::default()
                };
                self.push_path_item(geometry, Arrangement::RegionStrokeFirst, paint);
            }
            RegionRecord::InvertRegion(_) => self.loss.push(
                LOSS_REGION_INVERT_UNSUPPORTED,
                format!(
                    "InvertRegion at offset {offset} requires pixel inversion and is not played"
                ),
            ),
            RegionRecord::PaintRegion(region) => {
                let Some(value) = self.region_object(*region, offset, "PaintRegion") else {
                    return;
                };
                let fill = self.fill_now();
                self.emit_region_fill(&value, fill);
            }
        }
    }

    // --- brushes and patterns ----------------------------------------------

    fn visit_brush(&mut self, record: &wmf::Record, brush: &BrushRecord) {
        let value = match brush {
            BrushRecord::CreatePatternBrush(pattern) => self.create_pattern_brush(record, pattern),
            BrushRecord::DibCreatePatternBrush(pattern) => {
                self.create_dib_pattern_brush(record, pattern)
            }
        };
        self.store_object(record, Object::Brush(value));
    }

    fn create_pattern_brush(&mut self, record: &wmf::Record, pattern: &PatternBrush) -> BrushValue {
        let palette = self.current_palette();
        let mono = [self.dc.bk_color, self.dc.text_color];
        let result = decode_bitmap16_rgba(
            pattern.width,
            pattern.height,
            pattern.planes,
            pattern.bits_pixel,
            &pattern.pattern,
            mono,
            palette.as_deref(),
        );
        self.resolve_pattern(result, "pattern brush", record.offset())
            .unwrap_or(BrushValue::Null)
    }

    fn create_dib_pattern_brush(
        &mut self,
        record: &wmf::Record,
        pattern: &DibPatternBrush,
    ) -> BrushValue {
        let palette = self.current_palette();
        let usage = pattern.effective_color_usage();
        let result = decode_dib_rgba(&pattern.target, usage, palette.as_deref());
        self.resolve_pattern(result, "DIB pattern brush", record.offset())
            .unwrap_or(BrushValue::Null)
    }

    fn resolve_pattern(
        &mut self,
        result: Result<RasterImage, RasterIssue>,
        what: &str,
        offset: usize,
    ) -> Option<BrushValue> {
        let image = match result {
            Ok(image) => image,
            Err(issue) => {
                self.raster_issue_loss(issue, what, offset);
                return None;
            }
        };
        let Some((raster, width, height)) = raster_image_parts(image) else {
            self.loss.push(
                LOSS_DIB_UNSUPPORTED,
                format!("{what} at offset {offset} could not be encoded as a raster"),
            );
            return None;
        };
        let id = self.next_pattern_id;
        self.next_pattern_id = self.next_pattern_id.saturating_add(1);
        self.items.push(Item::DefineRasterPattern(RasterPatternDef {
            id,
            raster,
            width,
            height,
        }));
        Some(BrushValue::Pattern {
            reference: format!("img-{id}-ref"),
        })
    }

    fn raster_issue_loss(&mut self, issue: RasterIssue, what: &str, offset: usize) {
        match issue {
            RasterIssue::PaletteMissing => self.loss.push(
                LOSS_PALETTE_MISSING,
                format!("{what} at offset {offset} needs a logical palette that is not selected"),
            ),
            RasterIssue::Unsupported => self.loss.push(
                LOSS_DIB_UNSUPPORTED,
                format!("{what} at offset {offset} is not a supported bitmap payload"),
            ),
        }
    }

    // --- bitmap records ----------------------------------------------------

    fn visit_bitmap(&mut self, record: &wmf::Record, bitmap: &BitmapRecord) {
        match bitmap {
            BitmapRecord::BitBlt(value) => self.play_blt(record, value, false),
            BitmapRecord::DibBitBlt(value) => self.play_blt(record, value, true),
            BitmapRecord::StretchBlt(value) => self.play_stretch_blt(record, value, false),
            BitmapRecord::DibStretchBlt(value) => self.play_stretch_blt(record, value, true),
            BitmapRecord::SetDibToDev(value) => self.play_set_dib_to_dev(record, value),
            BitmapRecord::StretchDib(value) => self.play_stretch_dib(record, value),
        }
    }

    fn decode_bitmap16_bytes(
        &mut self,
        bytes: &[u8],
        what: &str,
        offset: usize,
    ) -> Option<RasterImage> {
        let parsed = wmf::dib::Bitmap16::parse(bytes, &crate::ParseLimits::default());
        let Some(bitmap) = parsed.ok().flatten() else {
            self.loss.push(
                LOSS_DIB_UNSUPPORTED,
                format!("{what} at offset {offset} is not a decodable Bitmap16 payload"),
            );
            return None;
        };
        let palette = self.current_palette();
        let mono = [self.dc.bk_color, self.dc.text_color];
        let result = decode_bitmap16_rgba(
            bitmap.width,
            bitmap.height,
            bitmap.planes,
            bitmap.bits_pixel,
            &bitmap.pixels,
            mono,
            palette.as_deref(),
        );
        match result {
            Ok(image) => Some(image),
            Err(issue) => {
                self.raster_issue_loss(issue, what, offset);
                None
            }
        }
    }

    fn decode_dib_bytes(
        &mut self,
        bytes: &[u8],
        usage: u16,
        what: &str,
        offset: usize,
    ) -> Option<RasterImage> {
        let palette = self.current_palette();
        let result = decode_dib_rgba(bytes, usage, palette.as_deref());
        match result {
            Ok(image) => Some(image),
            Err(issue) => {
                self.raster_issue_loss(issue, what, offset);
                None
            }
        }
    }

    /// Applies the transfer operation: `true` means the record is fully
    /// handled (a solid fill was emitted or a loss recorded); `false` means
    /// `SRCCOPY` and the source bitmap should be placed.
    fn apply_raster_op(
        &mut self,
        record: &wmf::Record,
        operation: u32,
        destination: FittedBox,
    ) -> bool {
        match operation {
            SRCCOPY => false,
            BLACKNESS => {
                self.emit_solid_rect(destination, Color::black());
                true
            }
            WHITENESS => {
                self.emit_solid_rect(destination, Color::white());
                true
            }
            other => {
                self.loss.push(
                    LOSS_RASTER_OP_UNSUPPORTED,
                    format!(
                        "raster operation 0x{other:08x} at offset {} is not represented",
                        record.offset()
                    ),
                );
                true
            }
        }
    }

    fn emit_solid_rect(&mut self, destination: FittedBox, color: Color) {
        let paint = PathPaint {
            fill: Some(Fill::solid(color)),
            stroke: None,
            clip: self.clip_id(),
            ..Default::default()
        };
        self.push_shape(
            ShapeKind::Rect {
                x: destination.x,
                y: destination.y,
                width: destination.width,
                height: destination.height,
            },
            paint,
        );
    }

    fn crop_mismatch(
        &mut self,
        record: &wmf::Record,
        image: &RasterImage,
        source_x: f64,
        source_y: f64,
        source_width: f64,
        source_height: f64,
    ) {
        let Some((width, height)) = raster_image_dims(image) else {
            return;
        };
        let width = width as f64;
        let height = height as f64;
        let matches = source_x == 0.0
            && source_y == 0.0
            && (source_width.abs() - width).abs() < 0.5
            && (source_height.abs() - height).abs() < 0.5;
        if !matches {
            self.loss.push(
                LOSS_BITMAP_CROP_UNSUPPORTED,
                format!(
                    "bitmap transfer at offset {} selects a source rectangle ({source_x}, {source_y}, {source_width} x {source_height}) that does not cover the {width} x {height} image; the full image is placed at the destination",
                    record.offset()
                ),
            );
        }
    }

    fn emit_raster_image(&mut self, image: RasterImage, destination: FittedBox, offset: usize) {
        let Some((raster, _, _)) = raster_image_parts(image) else {
            self.loss.push(
                LOSS_DIB_UNSUPPORTED,
                format!("bitmap at offset {offset} could not be encoded as a raster"),
            );
            return;
        };
        let paint = PathPaint {
            fill: None,
            stroke: None,
            clip: self.clip_id(),
            ..Default::default()
        };
        self.items.push(Item::Draw(Draw {
            body: DrawBody::Image(ImageDraw {
                raster,
                arrangement: ImageArrangement::Calibrated {
                    width: destination.width,
                    height: destination.height,
                    x: destination.x,
                    y: destination.y,
                },
            }),
            paint,
            arrangement: Arrangement::RegionFillFirst,
            ..Default::default()
        }));
    }

    fn play_blt(&mut self, record: &wmf::Record, blt: &Blt, dib: bool) {
        let destination = self.mapped_rect(
            f64::from(blt.destination_x),
            f64::from(blt.destination_y),
            f64::from(blt.width),
            f64::from(blt.height),
        );
        if self.apply_raster_op(record, blt.raster_operation, destination) {
            return;
        }
        let Some(bytes) = blt.bitmap.as_deref() else {
            self.loss.push(
                LOSS_BITMAP_SOURCE_ABSENT,
                format!(
                    "bitmap record at offset {} has no source bitmap",
                    record.offset()
                ),
            );
            return;
        };
        let what = if dib {
            "DIB bitmap record"
        } else {
            "bitmap record"
        };
        let image = if dib {
            self.decode_dib_bytes(bytes, 0, what, record.offset())
        } else {
            self.decode_bitmap16_bytes(bytes, what, record.offset())
        };
        let Some(image) = image else {
            return;
        };
        self.crop_mismatch(
            record,
            &image,
            f64::from(blt.source_x),
            f64::from(blt.source_y),
            f64::from(blt.width),
            f64::from(blt.height),
        );
        self.emit_raster_image(image, destination, record.offset());
    }

    fn play_stretch_blt(&mut self, record: &wmf::Record, stretch: &StretchBlt, dib: bool) {
        let destination = self.mapped_rect(
            f64::from(stretch.destination_x),
            f64::from(stretch.destination_y),
            f64::from(stretch.destination_width),
            f64::from(stretch.destination_height),
        );
        if self.apply_raster_op(record, stretch.raster_operation, destination) {
            return;
        }
        let Some(bytes) = stretch.bitmap.as_deref() else {
            self.loss.push(
                LOSS_BITMAP_SOURCE_ABSENT,
                format!(
                    "stretch record at offset {} has no source bitmap",
                    record.offset()
                ),
            );
            return;
        };
        let what = if dib {
            "DIB stretch record"
        } else {
            "stretch record"
        };
        let image = if dib {
            self.decode_dib_bytes(bytes, 0, what, record.offset())
        } else {
            self.decode_bitmap16_bytes(bytes, what, record.offset())
        };
        let Some(image) = image else {
            return;
        };
        self.crop_mismatch(
            record,
            &image,
            f64::from(stretch.source_x),
            f64::from(stretch.source_y),
            f64::from(stretch.source_width),
            f64::from(stretch.source_height),
        );
        self.emit_raster_image(image, destination, record.offset());
    }

    fn play_set_dib_to_dev(&mut self, record: &wmf::Record, value: &SetDibToDev) {
        let destination = self.mapped_rect(
            f64::from(value.destination_x),
            f64::from(value.destination_y),
            f64::from(value.width),
            f64::from(value.height),
        );
        let Some(image) = self.decode_dib_bytes(
            &value.bitmap,
            value.color_usage,
            "SetDibToDev record",
            record.offset(),
        ) else {
            return;
        };
        if value.start_scan != 0 || value.scan_count != value.height {
            self.loss.push(
                LOSS_BITMAP_CROP_UNSUPPORTED,
                format!(
                    "SetDibToDev at offset {} transfers scans {}..{} of {}; the full image is placed at the destination",
                    record.offset(),
                    value.start_scan,
                    u32::from(value.start_scan) + u32::from(value.scan_count),
                    value.height
                ),
            );
        }
        self.crop_mismatch(
            record,
            &image,
            f64::from(value.source_x),
            f64::from(value.source_y),
            f64::from(value.width),
            f64::from(value.height),
        );
        self.emit_raster_image(image, destination, record.offset());
    }

    fn play_stretch_dib(&mut self, record: &wmf::Record, value: &StretchDib) {
        let destination = self.mapped_rect(
            f64::from(value.destination_x),
            f64::from(value.destination_y),
            f64::from(value.destination_width),
            f64::from(value.destination_height),
        );
        if self.apply_raster_op(record, value.raster_operation, destination) {
            return;
        }
        let Some(image) = self.decode_dib_bytes(
            &value.bitmap,
            value.color_usage,
            "StretchDib record",
            record.offset(),
        ) else {
            return;
        };
        self.crop_mismatch(
            record,
            &image,
            f64::from(value.source_x),
            f64::from(value.source_y),
            f64::from(value.source_width),
            f64::from(value.source_height),
        );
        self.emit_raster_image(image, destination, record.offset());
    }

    // --- text records ------------------------------------------------------

    fn visit_text(&mut self, record: &wmf::Record, text: &TextRecord) {
        let offset = record.offset();
        match text {
            TextRecord::TextOut { text, x, y, .. } => {
                self.check_update_cp(offset);
                self.push_text(offset, f64::from(*x), f64::from(*y), text, None);
            }
            TextRecord::ExtTextOut {
                text,
                x,
                y,
                options,
                rectangle,
                dx,
                ..
            } => {
                let options = *options;
                self.check_update_cp(offset);
                if options & 0x0002 != 0 {
                    if let Some(rect) = rectangle {
                        let bounds = self.mapped_box(
                            f64::from(rect.left),
                            f64::from(rect.top),
                            f64::from(rect.right),
                            f64::from(rect.bottom),
                        );
                        let color = self.dc.bk_color;
                        let paint = PathPaint {
                            fill: Some(Fill::solid(color)),
                            stroke: None,
                            clip: self.clip_id(),
                            ..Default::default()
                        };
                        self.push_shape(
                            ShapeKind::Rect {
                                x: bounds.x,
                                y: bounds.y,
                                width: bounds.width,
                                height: bounds.height,
                            },
                            paint,
                        );
                    }
                }
                if let Some(values) = dx {
                    if values.iter().any(|value| *value != 0) {
                        self.loss.push(
                            LOSS_TEXT_SPACING,
                            format!(
                                "ExtTextOut at offset {offset} carries character displacements that the drawing model does not represent"
                            ),
                        );
                    }
                }
                let other = options & !(0x0002 | 0x0004 | 0x0010);
                if other != 0 {
                    self.loss.push(
                        LOSS_TEXT_OPTIONS,
                        format!(
                            "ExtTextOut at offset {offset} uses options 0x{other:04x} that the drawing model does not represent"
                        ),
                    );
                }
                if options & 0x0010 != 0 {
                    self.loss.push(
                        LOSS_TEXT_GLYPH_INDEX,
                        format!(
                            "ExtTextOut at offset {offset} uses ETO_GLYPH_INDEX and is not played as text"
                        ),
                    );
                    return;
                }
                let clip_override = if options & 0x0004 != 0 {
                    match rectangle {
                        Some(rect) => Some(self.defined_text_clip(rect)),
                        None => {
                            self.loss.push(
                                LOSS_TEXT_OPTIONS,
                                format!(
                                    "ExtTextOut at offset {offset} sets ETO_CLIPPED without a rectangle"
                                ),
                            );
                            None
                        }
                    }
                } else {
                    None
                };
                self.push_text(offset, f64::from(*x), f64::from(*y), text, clip_override);
            }
        }
    }

    fn check_update_cp(&mut self, offset: usize) {
        if self.dc.text_align & 0x0001 != 0 {
            self.loss.push(
                LOSS_TEXT_OPTIONS,
                format!(
                    "text run at offset {offset} has TA_UPDATECP set; the record position is used"
                ),
            );
        }
    }

    fn defined_text_clip(&mut self, rect: &TextRectangle) -> u32 {
        let bounds = self.mapped_box(
            f64::from(rect.left),
            f64::from(rect.top),
            f64::from(rect.right),
            f64::from(rect.bottom),
        );
        let fitted = match self.dc.clip {
            Some(clip) => intersect_boxes(clip.bounds, bounds),
            None => bounds,
        };
        self.define_bounds_clip(fitted)
    }

    fn text_content(&mut self, bytes: &[u8], offset: usize) -> String {
        let charset = self.dc.font.charset;
        if !matches!(charset, 0 | 1) && bytes.iter().any(|byte| *byte >= 0x80) {
            self.loss.push(
                LOSS_TEXT_CHARSET,
                format!(
                    "text run at offset {offset} uses charset {charset}; bytes are decoded as Windows-1252"
                ),
            );
        }
        cp1252_to_utf8(bytes)
    }

    fn push_text(
        &mut self,
        offset: usize,
        x_logical: f64,
        y_logical: f64,
        bytes: &[u8],
        clip_override: Option<u32>,
    ) {
        let x = self.map_x(x_logical);
        let y = self.map_y(y_logical);
        let font = self.dc.font.clone();
        let content = self.text_content(bytes, offset);
        let scale = self.sf_y().abs();
        let height_units = if font.height == 0 {
            12.0
        } else {
            f64::from(font.height).abs()
        };
        let font_height = height_units * scale;
        let rotation = if font.escapement != 0 {
            let orientation = if self.sf_y() > 0.0 { -1.0 } else { 1.0 };
            Some((orientation * f64::from(font.escapement) / 10.0).trunc() as i32)
        } else {
            None
        };
        let align = self.dc.text_align;
        let anchor = if align & 0x06 == 0x06 || align & 0x04 == 0x04 {
            TextAnchor::Middle
        } else if align & 0x02 == 0x02 {
            TextAnchor::End
        } else {
            TextAnchor::Start
        };
        let baseline = if align & 0x18 == 0x18 || align & 0x18 == 0x08 {
            eikogram::BaselineMode::AtY
        } else {
            eikogram::BaselineMode::Raised
        };
        let paint = PathPaint {
            fill: None,
            stroke: None,
            clip: clip_override.or_else(|| self.clip_id()),
            ..Default::default()
        };
        self.items.push(Item::Draw(Draw {
            body: DrawBody::Text(TextDraw {
                x,
                y,
                font_height,
                face: font.face.clone(),
                color: self.dc.text_color,
                rotation,
                italic: font.italic,
                underline: font.underline,
                strikeout: font.strikeout,
                weight: i64::from(font.weight),
                anchor,
                baseline,
                content,
                native: None,
                font_continuation: false,
                device_run: None,
            }),
            paint,
            arrangement: Arrangement::RegionFillFirst,
            ..Default::default()
        }));
    }
}

#[derive(Clone, Copy)]
enum ArcKind {
    Arc,
    Chord,
    Pie,
}

fn extents_ratio(dc: &DcState) -> (f64, f64) {
    let sx = if dc.window_ext.0 != 0 {
        f64::from(dc.viewport_ext.0) / f64::from(dc.window_ext.0)
    } else {
        1.0
    };
    let sy = if dc.window_ext.1 != 0 {
        f64::from(dc.viewport_ext.1) / f64::from(dc.window_ext.1)
    } else {
        1.0
    };
    (sx, sy)
}

fn ellipse_radial(
    point: (f64, f64),
    rect: (f64, f64, f64, f64),
    radii_x: f64,
    radii_y: f64,
) -> (f64, f64) {
    let (left, top, right, bottom) = rect;
    let center_x = ((right + left) / 2.0).trunc();
    let center_y = ((bottom + top) / 2.0).trunc();
    if radii_x == 0.0 || radii_y == 0.0 {
        return (center_x, center_y);
    }
    let no_x = point.0 - center_x;
    let no_y = point.1 - center_y;
    if no_x == 0.0 {
        let sign = if no_y < 0.0 { -1.0 } else { 1.0 };
        return (center_x, sign * radii_y + center_y);
    }
    if no_y == 0.0 {
        let sign = if no_x < 0.0 { -1.0 } else { 1.0 };
        return (sign * radii_x + center_x, center_y);
    }
    let slope = no_y / no_x;
    let isect_x = (if no_x < 0.0 { -1.0 } else { 1.0 })
        * (1.0 / ((1.0 / radii_x).powi(2) + (slope / radii_y).powi(2))).sqrt()
        + center_x;
    let isect_y = (if no_y < 0.0 { -1.0 } else { 1.0 })
        * (1.0 / ((1.0 / (slope * radii_x)).powi(2) + (1.0 / radii_y).powi(2))).sqrt()
        + center_y;
    (isect_x, isect_y)
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl Bounds {
    fn empty() -> Self {
        Bounds {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }
    fn include(&mut self, x: f64, y: f64) {
        if x.is_finite() && y.is_finite() {
            self.min_x = self.min_x.min(x);
            self.min_y = self.min_y.min(y);
            self.max_x = self.max_x.max(x);
            self.max_y = self.max_y.max(y);
        }
    }
    fn include_box(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.include(x, y);
        self.include(x + width, y + height);
    }
    fn is_empty(&self) -> bool {
        self.min_x > self.max_x || self.min_y > self.max_y
    }
    fn merge(&mut self, other: Bounds) {
        if !other.is_empty() {
            self.include(other.min_x, other.min_y);
            self.include(other.max_x, other.max_y);
        }
    }
}

fn content_bounds(items: &[Item]) -> Option<Bounds> {
    let mut acc = Bounds::empty();
    for item in items {
        let Item::Draw(draw) = item else {
            continue;
        };
        let mut bounds = Bounds::empty();
        match &draw.body {
            DrawBody::Shape(shape) => match shape.kind {
                ShapeKind::Rect {
                    x,
                    y,
                    width,
                    height,
                }
                | ShapeKind::RoundedRect {
                    x,
                    y,
                    width,
                    height,
                    ..
                } => bounds.include_box(x, y, width, height),
                ShapeKind::Ellipse { cx, cy, rx, ry } => {
                    bounds.include(cx - rx, cy - ry);
                    bounds.include(cx + rx, cy + ry);
                }
            },
            DrawBody::Path(path) => {
                let mut last = (0.0, 0.0);
                for segment in &path.geometry.segments {
                    match *segment {
                        Segment::MoveTo { x, y } | Segment::LineTo { x, y } => {
                            bounds.include(x, y);
                            last = (x, y);
                        }
                        Segment::CubicTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                        } => {
                            bounds.include(x1, y1);
                            bounds.include(x2, y2);
                            bounds.include(x, y);
                            last = (x, y);
                        }
                        Segment::ArcTo { rx, ry, x, y, .. } => {
                            bounds.include(last.0 - rx, last.1 - ry);
                            bounds.include(last.0 + rx, last.1 + ry);
                            bounds.include(x, y);
                            last = (x, y);
                        }
                        Segment::Close => {}
                    }
                }
            }
            DrawBody::Text(text) => {
                let width = text.content.chars().count() as f64 * text.font_height * 0.5;
                bounds.include(text.x, text.y - text.font_height);
                bounds.include(text.x + width, text.y + text.font_height);
            }
            DrawBody::Image(image) => match &image.arrangement {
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
                } => bounds.include_box(*x, *y, *width, *height),
                ImageArrangement::BodyBounds {
                    x,
                    y,
                    width,
                    height,
                } => bounds.include_box(*x as f64, *y, *width as f64, *height as f64),
                ImageArrangement::Device {
                    bounds: device,
                    destination,
                    extent,
                } => {
                    bounds.include(device.left as f64, device.top as f64);
                    bounds.include(device.right as f64, device.bottom as f64);
                    bounds.include_box(
                        destination.x as f64,
                        destination.y as f64,
                        extent.x as f64,
                        extent.y as f64,
                    );
                }
            },
            DrawBody::BareRect(rect) => {
                if let (Ok(x), Ok(y), Ok(width), Ok(height)) = (
                    rect.x.parse::<f64>(),
                    rect.y.parse::<f64>(),
                    rect.width.parse::<f64>(),
                    rect.height.parse::<f64>(),
                ) {
                    bounds.include_box(x, y, width, height);
                }
            }
        }
        acc.merge(bounds);
    }
    if acc.is_empty() {
        None
    } else {
        Some(acc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dib_info(width: i32, height: i32, bits: u16, compression: u32, image_size: u32) -> Vec<u8> {
        let mut header = 40u32.to_le_bytes().to_vec();
        header.extend_from_slice(&width.to_le_bytes());
        header.extend_from_slice(&height.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&bits.to_le_bytes());
        header.extend_from_slice(&compression.to_le_bytes());
        header.extend_from_slice(&image_size.to_le_bytes());
        header.extend_from_slice(&0i32.to_le_bytes());
        header.extend_from_slice(&0i32.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header
    }

    fn pixels(image: Result<RasterImage, RasterIssue>) -> Vec<u8> {
        match image {
            Ok(RasterImage::Rgba { rgba, .. }) => rgba,
            Ok(RasterImage::Raster(_)) => panic!("expected RGBA pixels"),
            Err(issue) => panic!("decode failed: {issue:?}"),
        }
    }

    #[test]
    fn bitmap16_rows_are_bottom_up_with_16_bit_aligned_strides() {
        let mono = [Color::new(1, 2, 3), Color::new(4, 5, 6)];
        // Width 2, height 2, 1 bpp: stride 2 bytes per row, two rows stored
        // bottom-up. Bottom row bits 01, top row bits 10.
        let rgba = pixels(decode_bitmap16_rgba(
            2,
            2,
            1,
            1,
            &[0x40, 0x00, 0x80, 0x00],
            mono,
            None,
        ));
        assert_eq!(
            rgba,
            vec![
                4, 5, 6, 255, 1, 2, 3, 255, // top row: 1, 0
                1, 2, 3, 255, 4, 5, 6, 255, // bottom row: 0, 1
            ]
        );
    }

    #[test]
    fn bitmap16_palette_indices_resolve_through_the_device_palette() {
        let palette = [Color::new(10, 0, 0), Color::new(0, 20, 0)];
        // 8-bpp Bitmap16 rows are 16-bit aligned: width 1 is a 2-byte row.
        let rgba = pixels(decode_bitmap16_rgba(
            1,
            2,
            1,
            8,
            &[0x01, 0, 0x00, 0],
            [Color::black(), Color::white()],
            Some(&palette),
        ));
        assert_eq!(
            rgba,
            vec![10, 0, 0, 255, 0, 20, 0, 255],
            "top row index 0 is red, bottom row index 1 is green"
        );
        assert_eq!(
            decode_bitmap16_rgba(
                1,
                1,
                1,
                8,
                &[0, 0, 0, 0],
                [Color::black(), Color::white()],
                None
            )
            .err(),
            Some(RasterIssue::PaletteMissing)
        );
    }

    #[test]
    fn core_dib_palette_and_pixels_decode() {
        let raw = [
            12, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, 255, 255, 255, 0x80, 0, 0, 0,
        ];
        let rgba = pixels(decode_dib_rgba(&raw, 0, None));
        assert_eq!(rgba, vec![255, 255, 255, 255]);
    }

    #[test]
    fn dib_pal_usage_resolves_indices_through_the_selected_palette() {
        let palette = [Color::new(255, 0, 0), Color::new(0, 0, 255)];
        // DIB_PAL_INDICES: no color table, the pixel index selects palette[1].
        let mut raw = dib_info(1, 1, 8, 0, 0);
        raw.extend_from_slice(&[1, 0, 0, 0]);
        assert_eq!(
            pixels(decode_dib_rgba(&raw, 2, Some(&palette))),
            vec![0, 0, 255, 255]
        );
        assert_eq!(
            decode_dib_rgba(&raw, 2, None).err(),
            Some(RasterIssue::PaletteMissing)
        );
        // DIB_PAL_COLORS: the 16-bit color table entry selects palette[1].
        let mut raw = dib_info(1, 1, 8, 0, 0);
        raw[32..36].copy_from_slice(&1u32.to_le_bytes()); // colors_used = 1
        raw.extend_from_slice(&1u16.to_le_bytes());
        raw.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(
            pixels(decode_dib_rgba(&raw, 1, Some(&palette))),
            vec![0, 0, 255, 255]
        );
    }

    #[test]
    fn dib_alpha_zero_rule_and_row_stride() {
        // 32-bpp BGRX 1x1: alpha zero becomes opaque; colors stay BGR->RGB.
        let mut raw = dib_info(1, 1, 32, 0, 0);
        raw.extend_from_slice(&[10, 20, 30, 0]);
        assert_eq!(
            pixels(decode_dib_rgba(&raw, 0, None)),
            vec![30, 20, 10, 255]
        );
        // 24-bpp 2x1: stride rounds up to 4 bytes; the row is BGR BGR.
        let mut raw = dib_info(2, 1, 24, 0, 0);
        raw.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0]);
        assert_eq!(
            pixels(decode_dib_rgba(&raw, 0, None)),
            vec![3, 2, 1, 255, 6, 5, 4, 255]
        );
    }

    #[test]
    fn compressed_dib_payload_honours_declared_image_size() {
        let mut raw = dib_info(1, 1, 0, 5, 4);
        raw.extend_from_slice(&[0x89, b'P', b'N', b'G', 0xde, 0xad]);
        let Ok(RasterImage::Raster(raster)) = decode_dib_rgba(&raw, 0, None) else {
            panic!("expected a pass-through PNG raster");
        };
        assert_eq!(raster.format, RasterFormat::Png);
        assert_eq!(raster.payload, vec![0x89, b'P', b'N', b'G']);
    }
}
