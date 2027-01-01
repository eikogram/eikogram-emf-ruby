//! WMF playback into the Eikogram Drawing Model (claricle/claricle#191).
//!
//! Every test builds real standard/placeable WMF bytes, parses them through
//! `wmf::parse`, and plays the parsed model through `eikogram::wmf::playback`.

use eikogram::{
    Arrangement, BaselineMode, Draw, DrawBody, Drawing, FillStyle, ImageArrangement, Item, LineCap,
    LineJoin, LossReport, Segment, ShapeKind, Stroke, TextAnchor, ToDrawing, Width,
};
use eikogram_emf::eikogram::wmf::{
    playback, PlaybackFailure, LOSS_BITMAP_SOURCE_ABSENT, LOSS_BRUSH_STYLE_UNSUPPORTED,
    LOSS_DIB_UNSUPPORTED, LOSS_ESCAPE_UNSUPPORTED, LOSS_FLOOD_FILL_UNSUPPORTED,
    LOSS_LAYOUT_UNSUPPORTED, LOSS_MAP_MODE_UNSUPPORTED, LOSS_OBJECT_INVALID,
    LOSS_OBJECT_TABLE_FULL, LOSS_PEN_STYLE_UNSUPPORTED, LOSS_POLY_FILL_MODE_UNSUPPORTED,
    LOSS_RASTER_OP_UNSUPPORTED, LOSS_RECORD_MALFORMED, LOSS_RECORD_UNSUPPORTED,
    LOSS_REGION_INVERT_UNSUPPORTED, LOSS_RESTORE_DC_INVALID, LOSS_ROP2_UNSUPPORTED,
    LOSS_TEXT_GLYPH_INDEX, LOSS_TEXT_SPACING,
};
use eikogram_emf::wmf;
use eikogram_emf::ParseLimits;

// ---------------------------------------------------------------------------
// WMF byte builders
// ---------------------------------------------------------------------------

fn words(values: &[i16]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn u16s(values: &[u16]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn record(function: u16, body: &[u8]) -> Vec<u8> {
    assert_eq!(body.len() % 2, 0, "record bodies are word aligned");
    let mut out = ((body.len() as u32 + 6) / 2).to_le_bytes().to_vec();
    out.extend_from_slice(&function.to_le_bytes());
    out.extend_from_slice(body);
    out
}

struct Wmf {
    records: Vec<Vec<u8>>,
    objects: u16,
}

impl Wmf {
    fn new() -> Self {
        Wmf {
            records: Vec::new(),
            objects: 64,
        }
    }

    fn record(mut self, function: u16, body: &[u8]) -> Self {
        self.records.push(record(function, body));
        self
    }

    fn with_objects(mut self, objects: u16) -> Self {
        self.objects = objects;
        self
    }

    fn standard(&self) -> Vec<u8> {
        let mut records = self.records.clone();
        records.push(record(0, &[]));
        let total_words = 9 + records.iter().map(|record| record.len() / 2).sum::<usize>();
        let max_record = records
            .iter()
            .map(|record| record.len() / 2)
            .max()
            .unwrap_or(0) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&9u16.to_le_bytes());
        out.extend_from_slice(&0x0300u16.to_le_bytes());
        out.extend_from_slice(&(total_words as u32).to_le_bytes());
        out.extend_from_slice(&self.objects.to_le_bytes());
        out.extend_from_slice(&max_record.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        for record in records {
            out.extend_from_slice(&record);
        }
        out
    }

    fn placeable(&self, bounds: (i16, i16, i16, i16), inch: u16) -> Vec<u8> {
        placeable(&self.standard(), bounds, inch)
    }
}

fn placeable(standard: &[u8], bounds: (i16, i16, i16, i16), inch: u16) -> Vec<u8> {
    let mut bytes = wmf::PLACEABLE_MAGIC.to_le_bytes().to_vec();
    for word in [
        0u16,
        bounds.0 as u16,
        bounds.1 as u16,
        bounds.2 as u16,
        bounds.3 as u16,
        inch,
    ] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(&0u32.to_le_bytes());
    let checksum = bytes.chunks_exact(2).fold(0u16, |sum, pair| {
        sum ^ u16::from_le_bytes([pair[0], pair[1]])
    });
    bytes.extend_from_slice(&checksum.to_le_bytes());
    bytes.extend_from_slice(standard);
    bytes
}

fn parse(bytes: &[u8]) -> wmf::Document {
    let document = wmf::parse(bytes, &ParseLimits::default()).expect("parse WMF");
    assert!(
        document.diagnostics().is_empty(),
        "unexpected diagnostics: {:?}",
        document.diagnostics()
    );
    document
}

fn play(bytes: &[u8]) -> (Drawing, LossReport) {
    playback(&parse(bytes)).expect("playback")
}

fn play_recovering(bytes: &[u8]) -> (Drawing, LossReport) {
    let document = wmf::parse(bytes, &ParseLimits::default()).expect("parse WMF");
    playback(&document).expect("playback")
}

fn draws(drawing: &Drawing) -> Vec<&Draw> {
    drawing
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Draw(draw) => Some(draw),
            _ => None,
        })
        .collect()
}

fn rect_body(left: i16, top: i16, right: i16, bottom: i16) -> Vec<u8> {
    words(&[bottom, right, top, left])
}

fn pen_body(style: u16, width: i16, color: u32) -> Vec<u8> {
    let mut body = u16s(&[style]);
    body.extend_from_slice(&words(&[width, 0]));
    body.extend_from_slice(&color.to_le_bytes());
    body
}

fn brush_body(style: u16, color: u32, hatch: u16) -> Vec<u8> {
    let mut body = u16s(&[style]);
    body.extend_from_slice(&color.to_le_bytes());
    body.extend_from_slice(&u16s(&[hatch]));
    body
}

fn font_body(
    height: i16,
    weight: i16,
    italic: u8,
    underline: u8,
    strike_out: u8,
    face: &[u8],
) -> Vec<u8> {
    let mut body = words(&[height, 0, 0, 0, weight]);
    body.extend_from_slice(&[italic, underline, strike_out, 0, 0, 0, 0, 0]);
    let mut name = [0u8; 32];
    name[..face.len()].copy_from_slice(face);
    body.extend_from_slice(&name);
    body
}

fn text_out_body(x: i16, y: i16, text: &[u8]) -> Vec<u8> {
    let mut body = (text.len() as i16).to_le_bytes().to_vec();
    body.extend_from_slice(text);
    if text.len() % 2 == 1 {
        body.push(0);
    }
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&x.to_le_bytes());
    body
}

fn ext_text_out_body(
    x: i16,
    y: i16,
    options: u16,
    rectangle: Option<(i16, i16, i16, i16)>,
    text: &[u8],
    dx: Option<&[i16]>,
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&(text.len() as i16).to_le_bytes());
    body.extend_from_slice(&options.to_le_bytes());
    if let Some((left, top, right, bottom)) = rectangle {
        body.extend_from_slice(&words(&[left, top, right, bottom]));
    }
    body.extend_from_slice(text);
    if text.len() % 2 == 1 {
        body.push(0);
    }
    if let Some(values) = dx {
        body.extend_from_slice(&words(values));
    }
    body
}

type ScanSpan = (u16, u16, Vec<(u16, u16)>);

fn region_body(bounds: (i16, i16, i16, i16), scans: &[ScanSpan]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut size = 22usize;
    let mut max_scan = 0usize;
    for (_, _, lines) in scans {
        let points = lines.len() * 2;
        max_scan = max_scan.max(points);
        size += 8 + points * 2;
    }
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&6u16.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&words(&[
        size as i16,
        scans.len() as i16,
        max_scan as i16,
        bounds.0,
        bounds.1,
        bounds.2,
        bounds.3,
    ]));
    for (top, bottom, lines) in scans {
        let count = (lines.len() * 2) as u16;
        body.extend_from_slice(&u16s(&[count, *top, *bottom]));
        for (left, right) in lines {
            body.extend_from_slice(&u16s(&[*left, *right]));
        }
        body.extend_from_slice(&u16s(&[count]));
    }
    body
}

fn bitblt_body(
    rop: u32,
    source: (i16, i16),
    size: (i16, i16),
    destination: (i16, i16),
    bitmap: &[u8],
) -> Vec<u8> {
    let mut body = rop.to_le_bytes().to_vec();
    body.extend_from_slice(&words(&[
        source.1,
        source.0,
        size.1,
        size.0,
        destination.1,
        destination.0,
    ]));
    body.extend_from_slice(bitmap);
    body
}

fn stretch_body(
    rop: u32,
    source: (i16, i16, i16, i16),
    destination: (i16, i16, i16, i16),
    bitmap: &[u8],
) -> Vec<u8> {
    let mut body = rop.to_le_bytes().to_vec();
    body.extend_from_slice(&words(&[
        source.3,
        source.2,
        source.1,
        source.0,
        destination.3,
        destination.2,
        destination.1,
        destination.0,
    ]));
    body.extend_from_slice(bitmap);
    body
}

/// A 1x1 1-bpp Bitmap16: one padded scan line with the top bit set.
fn bitmap16() -> Vec<u8> {
    vec![0, 0, 1, 0, 1, 0, 2, 0, 1, 1, 0x80, 0]
}

/// A 1x1 1-bpp BITMAPCOREHEADER DIB with black/white entries.
fn dib_core() -> Vec<u8> {
    vec![
        12, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, 255, 255, 255, 0x80, 0, 0, 0,
    ]
}

/// A 1x1 8-bpp BITMAPINFOHEADER DIB with a single pixel index and no table
/// (DIB_PAL_INDICES form).
fn dib_info_no_table(pixel_index: u8) -> Vec<u8> {
    let mut body = 40u32.to_le_bytes().to_vec();
    body.extend_from_slice(&1i32.to_le_bytes()); // width
    body.extend_from_slice(&1i32.to_le_bytes()); // height (bottom-up)
    body.extend_from_slice(&1u16.to_le_bytes()); // planes
    body.extend_from_slice(&8u16.to_le_bytes()); // bit count
    body.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    body.extend_from_slice(&0u32.to_le_bytes()); // image size
    body.extend_from_slice(&0i32.to_le_bytes());
    body.extend_from_slice(&0i32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes()); // colors used
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&[pixel_index, 0, 0, 0]);
    body
}

fn last_loss_codes(loss: &LossReport) -> Vec<&str> {
    loss.entries()
        .iter()
        .map(|entry| entry.code.as_str())
        .collect()
}

// ---------------------------------------------------------------------------
// Coordinates, canvas and mapping modes
// ---------------------------------------------------------------------------

#[test]
fn placeable_bounds_anchor_the_canvas_and_window_viewport_origins_map_coordinates() {
    let bytes = Wmf::new()
        .record(0x020b, &words(&[10, 5])) // SetWindowOrg y=10 x=5
        .record(0x020d, &words(&[25, 15])) // SetViewportOrg y=25 x=15
        .record(0x041b, &rect_body(0, 0, 50, 40))
        .placeable((10, 20, 210, 120), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    assert_eq!(drawing.canvas.width, 200.0);
    assert_eq!(drawing.canvas.height, 100.0);
    assert_eq!(drawing.canvas.preamble.tx, -10.0);
    assert_eq!(drawing.canvas.preamble.ty, -20.0);
    assert_eq!(drawing.canvas.scale, 1);
    let items = draws(&drawing);
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 10.0,
                y: 15.0,
                width: 50.0,
                height: 40.0,
            },
        })
    );
    assert_eq!(items[0].arrangement, Arrangement::RegionFillFirst);
}

#[test]
fn anisotropic_isotropic_and_scaled_extents_map_coordinates() {
    let bytes = Wmf::new()
        .record(0x0103, &u16s(&[8])) // MM_ANISOTROPIC
        .record(0x020c, &words(&[100, 100])) // SetWindowExt y=100 x=100
        .record(0x020e, &words(&[50, 200])) // SetViewportExt y=50 x=200
        .record(0x041b, &rect_body(10, 20, 30, 40))
        .record(0x0410, &words(&[2, 1, 2, 1])) // ScaleWindowExt x/y by 1/2
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .record(0x0103, &u16s(&[7])) // MM_ISOTROPIC
        .record(0x020c, &words(&[100, 100]))
        .record(0x020e, &words(&[50, 200]))
        .record(0x041b, &rect_body(10, 20, 30, 40))
        .placeable((0, 0, 200, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 3);
    // MM_ANISOTROPIC: x scale 200/100 = 2, y scale 50/100 = 0.5.
    assert_eq!(
        items[0].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 20.0,
                y: 10.0,
                width: 40.0,
                height: 10.0,
            },
        })
    );
    // ScaleWindowExt halves the window extent: x scale 200/50 = 4.
    assert_eq!(
        items[1].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 10.0,
            },
        })
    );
    // MM_ISOTROPIC fits the smaller axis scale (0.5) on both axes.
    assert_eq!(
        items[2].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 5.0,
                y: 10.0,
                width: 10.0,
                height: 10.0,
            },
        })
    );
}

#[test]
fn metric_mapping_modes_scale_through_the_placeable_inch() {
    let bytes = Wmf::new()
        .record(0x0103, &u16s(&[4])) // MM_LOENGLISH: 0.01 inch, y up
        .record(0x041b, &rect_body(0, 0, 10, -10))
        .record(0x0103, &u16s(&[6])) // MM_TWIPS: 1/1440 inch, y up
        .record(0x041b, &rect_body(0, 0, 720, -360))
        .placeable((0, 0, 1440, 1440), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 2);
    let DrawBody::Shape(shape) = &items[0].body else {
        panic!("expected a shape");
    };
    let ShapeKind::Rect {
        x,
        y,
        width,
        height,
    } = shape.kind
    else {
        panic!("expected a rect");
    };
    assert!((x - 0.0).abs() < 1e-9);
    assert!((y - 0.0).abs() < 1e-9);
    assert!((width - 144.0).abs() < 1e-9, "{width}");
    assert!((height - 144.0).abs() < 1e-9, "{height}");
    assert_eq!(
        items[1].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 720.0,
                height: 360.0,
            },
        })
    );
}

#[test]
fn offset_origins_and_partial_extents_follow_the_transform() {
    let bytes = Wmf::new()
        .record(0x020b, &words(&[0, 10])) // SetWindowOrg x=10
        .record(0x020f, &words(&[0, 5])) // OffsetWindowOrg += 5
        .record(0x020d, &words(&[0, 20])) // SetViewportOrg x=20
        .record(0x0211, &words(&[0, 2])) // OffsetViewportOrg += 2
        .record(0x041b, &rect_body(20, 0, 30, 10))
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    // x = (20 - 15) + 22 = 27, width = 10.
    assert_eq!(
        items[0].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 27.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        })
    );
}

// ---------------------------------------------------------------------------
// Objects and paint
// ---------------------------------------------------------------------------

#[test]
fn pen_brush_and_stock_selection_resolve_paint() {
    let red = 0x0000_00FF; // 0x00BBGGRR
    let green = 0x0000_FF00;
    let blue = 0x00FF_0000;
    let bytes = Wmf::new()
        .record(0x02fa, &pen_body(0, 2, red))
        .record(0x02fc, &brush_body(0, green, 0))
        .record(0x012d, &u16s(&[0])) // SelectObject pen 0
        .record(0x012d, &u16s(&[1])) // SelectObject brush 1
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .record(0x02fc, &brush_body(1, blue, 0))
        .record(0x012d, &u16s(&[2]))
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .record(0x012d, &u16s(&[0x8008])) // stock NULL_PEN
        .record(0x012d, &u16s(&[0x8004])) // stock BLACK_BRUSH
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 3);
    assert_eq!(
        items[0].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::Solid {
            color: eikogram::Color::new(0, 255, 0)
        })
    );
    let Some(Stroke::Solid {
        color,
        width,
        cap,
        join,
        ..
    }) = &items[0].paint.stroke
    else {
        panic!("expected a solid stroke: {:?}", items[0].paint.stroke);
    };
    assert_eq!(*color, eikogram::Color::new(255, 0, 0));
    assert_eq!(*width, Width::Scaled(2.0));
    assert_eq!(*cap, Some(LineCap::Round));
    assert_eq!(*join, Some(LineJoin::Round));
    // Hollow brush: fill style None, pen unchanged.
    assert_eq!(
        items[1].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::None)
    );
    assert!(items[1].paint.stroke.is_some());
    // Null pen + stock black brush.
    assert_eq!(
        items[2].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::Solid {
            color: eikogram::Color::black()
        })
    );
    assert!(items[2].paint.stroke.is_none());
}

#[test]
fn ellipse_roundrect_polygon_polyline_and_poly_polygon_geometry() {
    let bytes = Wmf::new()
        .record(0x0418, &rect_body(0, 0, 100, 60)) // Ellipse
        .record(0x061c, &words(&[10, 20, 60, 100, 0, 0])) // RoundRect h=10 w=20
        .record(
            0x0324,
            &words(&[3, 0, 0, 50, 0, 50, 50]), // Polygon (x,y pairs)
        )
        .record(
            0x0325,
            &words(&[3, 0, 0, 10, 20, 30, 40]), // Polyline
        )
        .record(
            0x0538,
            &words(&[2, 3, 3, 0, 0, 10, 0, 10, 10, 20, 20, 30, 20, 30, 30]),
        )
        .record(0x0214, &words(&[10, 10])) // MoveTo y=10 x=10
        .record(0x0213, &words(&[40, 30])) // LineTo y=40 x=30
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 6);
    assert_eq!(
        items[0].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Ellipse {
                cx: 50.0,
                cy: 30.0,
                rx: 50.0,
                ry: 30.0,
            },
        })
    );
    assert_eq!(
        items[1].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::RoundedRect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 60.0,
                rx: 10.0,
                ry: 5.0,
            },
        })
    );
    let DrawBody::Path(polygon) = &items[2].body else {
        panic!("expected polygon path");
    };
    assert_eq!(items[2].arrangement, Arrangement::RegionStrokeFirst);
    assert_eq!(
        polygon.geometry.segments,
        vec![
            Segment::MoveTo { x: 0.0, y: 0.0 },
            Segment::LineTo { x: 50.0, y: 0.0 },
            Segment::LineTo { x: 50.0, y: 50.0 },
            Segment::Close,
        ]
    );
    let DrawBody::Path(polyline) = &items[3].body else {
        panic!("expected polyline path");
    };
    assert_eq!(
        items[3].arrangement,
        Arrangement::ContourOpen {
            leading_fill_space: false
        }
    );
    assert_eq!(
        polyline.geometry.segments,
        vec![
            Segment::MoveTo { x: 0.0, y: 0.0 },
            Segment::LineTo { x: 10.0, y: 20.0 },
            Segment::LineTo { x: 30.0, y: 40.0 },
        ]
    );
    assert!(items[3].paint.fill.is_none());
    assert!(items[3].paint.stroke.is_some());
    let DrawBody::Path(multi) = &items[4].body else {
        panic!("expected poly polygon path");
    };
    assert_eq!(items[4].arrangement, Arrangement::RegionFillFirst);
    let closes = multi
        .geometry
        .segments
        .iter()
        .filter(|segment| matches!(segment, Segment::Close))
        .count();
    let moves = multi
        .geometry
        .segments
        .iter()
        .filter(|segment| matches!(segment, Segment::MoveTo { .. }))
        .count();
    assert_eq!((moves, closes), (2, 2));
    let DrawBody::Path(line) = &items[5].body else {
        panic!("expected line path");
    };
    assert_eq!(
        line.geometry.segments,
        vec![
            Segment::MoveTo { x: 10.0, y: 10.0 },
            Segment::LineTo { x: 30.0, y: 40.0 },
        ]
    );
}

#[test]
fn arc_chord_and_pie_use_the_ellipse_radials() {
    let arc = words(&[0, 50, 30, 100, 60, 100, 0, 0]);
    let bytes = Wmf::new()
        .record(0x0817, &arc) // Arc start (100,30) end (50,0)
        .record(0x0830, &arc) // Chord
        .record(0x081a, &arc) // Pie
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 3);
    let DrawBody::Path(arc_path) = &items[0].body else {
        panic!("expected arc path");
    };
    assert_eq!(
        items[0].arrangement,
        Arrangement::ContourOpen {
            leading_fill_space: true
        }
    );
    let arc_segments = arc_path.geometry.segments.as_slice();
    assert_eq!(arc_segments.len(), 2);
    let Segment::MoveTo { x, y } = &arc_segments[0] else {
        panic!("expected arc start");
    };
    assert_eq!((*x, *y), (100.0, 30.0));
    let Segment::ArcTo {
        rx,
        ry,
        large,
        sweep,
        x,
        y,
        ..
    } = &arc_segments[1]
    else {
        panic!("expected arc segment");
    };
    assert_eq!(
        (*rx, *ry, *large, *sweep, *x, *y),
        (50.0, 30.0, false, false, 50.0, 0.0)
    );
    let DrawBody::Path(chord) = &items[1].body else {
        panic!("expected chord path");
    };
    assert_eq!(items[1].arrangement, Arrangement::FormClosed);
    assert!(matches!(
        chord.geometry.segments.last(),
        Some(Segment::Close)
    ));
    let DrawBody::Path(pie) = &items[2].body else {
        panic!("expected pie path");
    };
    assert_eq!(items[2].arrangement, Arrangement::FormClosed);
    let pie_segments = pie.geometry.segments.as_slice();
    assert_eq!(pie_segments.len(), 4);
    assert!(matches!(pie_segments[0], Segment::MoveTo { .. }));
    assert!(matches!(pie_segments[1], Segment::ArcTo { .. }));
    let Segment::LineTo { x, y } = &pie_segments[2] else {
        panic!("expected pie chord");
    };
    assert_eq!((*x, *y), (50.0, 30.0));
    assert!(matches!(pie_segments[3], Segment::Close));
}

// ---------------------------------------------------------------------------
// State save and restore
// ---------------------------------------------------------------------------

#[test]
fn save_and_restore_dc_restores_pen_and_coordinate_state() {
    let red = 0x0000_00FF;
    let bytes = Wmf::new()
        .record(0x02fa, &pen_body(0, 1, red)) // pen 0
        .record(0x020b, &words(&[0, 10])) // SetWindowOrg x=10
        .record(0x041b, &rect_body(10, 0, 20, 10))
        .record(0x001e, &[]) // SaveDC
        .record(0x020b, &words(&[0, 0])) // SetWindowOrg x=0
        .record(0x020d, &words(&[5, 5])) // SetViewportOrg
        .record(0x012d, &u16s(&[0])) // SelectObject red pen
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .record(0x0127, &words(&[-1])) // RestoreDC(-1)
        .record(0x041b, &rect_body(10, 0, 20, 10))
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 3);
    assert_eq!(
        items[0].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        })
    );
    assert_eq!(
        items[1].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 5.0,
                y: 5.0,
                width: 10.0,
                height: 10.0,
            },
        })
    );
    let Stroke::Solid {
        color: red_color, ..
    } = items[1].paint.stroke.as_ref().unwrap()
    else {
        panic!("expected solid stroke");
    };
    assert_eq!(*red_color, eikogram::Color::new(255, 0, 0));
    // The restoration brought back both the default black pen and the
    // window origin.
    assert_eq!(items[2].body, items[0].body);
    let Stroke::Solid { color, .. } = items[2].paint.stroke.as_ref().unwrap() else {
        panic!("expected solid stroke");
    };
    assert_eq!(*color, eikogram::Color::black());
}

#[test]
fn invalid_restore_dc_is_loud_and_leaves_state_unchanged() {
    let bytes = Wmf::new()
        .record(0x0127, &words(&[-1]))
        .record(0x0127, &words(&[3]))
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play_recovering(&bytes);
    let codes = last_loss_codes(&loss);
    assert_eq!(
        codes,
        vec![LOSS_RESTORE_DC_INVALID, LOSS_RESTORE_DC_INVALID]
    );
    assert_eq!(draws(&drawing).len(), 1);
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

#[test]
fn textout_carries_font_position_colour_and_alignment() {
    let bytes = Wmf::new()
        .record(0x02fb, &font_body(-20, 700, 1, 1, 0, b"Arial"))
        .record(0x012d, &u16s(&[0]))
        .record(0x0209, &0x0000_00FFu32.to_le_bytes()) // SetTextColor red
        .record(0x012e, &u16s(&[0x001e])) // TA_CENTER | TA_BASELINE
        .record(0x0521, &text_out_body(100, 40, b"Hi"))
        .placeable((0, 0, 300, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 1);
    let DrawBody::Text(text) = &items[0].body else {
        panic!("expected a text run");
    };
    assert_eq!(text.x, 100.0);
    assert_eq!(text.y, 40.0);
    assert_eq!(text.font_height, 20.0);
    assert_eq!(text.face.as_deref(), Some("Arial"));
    assert_eq!(text.color, eikogram::Color::new(255, 0, 0));
    assert_eq!(text.weight, 700);
    assert!(text.italic);
    assert!(text.underline);
    assert!(!text.strikeout);
    assert_eq!(text.rotation, None);
    assert_eq!(text.anchor, TextAnchor::Middle);
    assert_eq!(text.baseline, BaselineMode::AtY);
    assert_eq!(text.content, "Hi");
    assert!(items[0].paint.fill.is_none());
    assert!(items[0].paint.stroke.is_none());
}

#[test]
fn exttextout_opaque_background_and_clip_are_emitted() {
    let bytes = Wmf::new()
        .record(
            0x0a32,
            &ext_text_out_body(
                15,
                30,
                0x0002 | 0x0004, // ETO_OPAQUE | ETO_CLIPPED
                Some((10, 10, 110, 50)),
                b"AB",
                Some(&[5, 7]),
            ),
        )
        .placeable((0, 0, 300, 100), 1440);
    let (drawing, loss) = play(&bytes);
    let codes = last_loss_codes(&loss);
    assert_eq!(codes, vec![LOSS_TEXT_SPACING]);
    assert_eq!(drawing.items.len(), 3);
    let items = draws(&drawing);
    // Background rectangle first.
    assert_eq!(
        items[0].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 10.0,
                y: 10.0,
                width: 100.0,
                height: 40.0,
            },
        })
    );
    assert_eq!(
        items[0].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::Solid {
            color: eikogram::Color::white()
        })
    );
    assert!(items[0].paint.stroke.is_none());
    // A clip definition follows, referenced by the text run alone.
    let Item::DefineClip(clip) = &drawing.items[1] else {
        panic!("expected a clip definition: {:?}", drawing.items);
    };
    assert_eq!(clip.id, 16807);
    let DrawBody::Text(text) = &items[1].body else {
        panic!("expected a text run");
    };
    assert_eq!(text.x, 15.0);
    assert_eq!(text.y, 30.0);
    assert_eq!(text.content, "AB");
    assert_eq!(text.anchor, TextAnchor::Start);
    assert_eq!(text.baseline, BaselineMode::Raised);
    assert_eq!(items[1].paint.clip, Some(clip.id));
}

#[test]
fn glyph_index_text_is_reported_and_skipped() {
    let bytes = Wmf::new()
        .record(0x0a32, &ext_text_out_body(0, 0, 0x0010, None, b"AB", None))
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert_eq!(last_loss_codes(&loss), vec![LOSS_TEXT_GLYPH_INDEX]);
    assert!(drawing.items.is_empty());
}

// ---------------------------------------------------------------------------
// Clipping and regions
// ---------------------------------------------------------------------------

#[test]
fn regions_fill_clip_and_offset() {
    let green = 0x0000_FF00;
    let bytes = Wmf::new()
        .record(0x02fc, &brush_body(0, green, 0)) // brush 0
        .record(
            0x06ff,
            &region_body((0, 0, 40, 20), &[(0, 20, vec![(0, 40)])]),
        ) // region 1
        .record(
            0x06ff,
            &region_body((10, 10, 30, 30), &[(10, 30, vec![(10, 30)])]),
        ) // region 2
        .record(0x012c, &u16s(&[1])) // SelectClipRegion 1
        .record(0x041b, &rect_body(0, 0, 100, 100))
        .record(0x0416, &words(&[50, 50, 10, 10])) // IntersectClipRect 10,10..50,50
        .record(0x041b, &rect_body(0, 0, 100, 100))
        .record(0x0228, &u16s(&[2, 0])) // FillRegion 2 with brush 0
        .record(0x012b, &u16s(&[2])) // PaintRegion 2 with current brush
        .record(0x0220, &words(&[0, 5])) // OffsetClipRgn x=5
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    // Rect, Rect, FillRegion path, PaintRegion path.
    assert_eq!(items.len(), 4);
    let Item::DefineClip(first_clip) = &drawing.items[0] else {
        panic!("expected first clip: {:?}", drawing.items);
    };
    assert_eq!(first_clip.id, 16807);
    match &first_clip.shape {
        eikogram::ClipShape::Path(path) => {
            assert_eq!(
                path.segments,
                vec![
                    Segment::MoveTo { x: 0.0, y: 0.0 },
                    Segment::LineTo { x: 40.0, y: 0.0 },
                    Segment::LineTo { x: 40.0, y: 20.0 },
                    Segment::LineTo { x: 0.0, y: 20.0 },
                    Segment::Close,
                ]
            );
        }
        other => panic!("expected a region clip path, got {other:?}"),
    }
    assert_eq!(items[0].paint.clip, Some(16807));
    let Item::DefineClip(second_clip) = &drawing.items[2] else {
        panic!("expected the intersected clip: {:?}", drawing.items);
    };
    assert_eq!(second_clip.id, 282475249);
    let eikogram::ClipShape::Bounds(geometry) = &second_clip.shape else {
        panic!("expected bounds clip");
    };
    // Intersection of (0,0..40,20) with (10,10..50,50) is 10,10..40,20.
    assert_eq!(geometry.segments[0], Segment::MoveTo { x: 10.0, y: 10.0 });
    assert_eq!(geometry.segments[2], Segment::LineTo { x: 40.0, y: 20.0 });
    assert_eq!(items[1].paint.clip, Some(282475249));
    // FillRegion fills with the referenced brush.
    let DrawBody::Path(fill_path) = &items[2].body else {
        panic!("expected region fill path");
    };
    assert_eq!(
        fill_path.geometry.segments[0],
        Segment::MoveTo { x: 10.0, y: 10.0 }
    );
    assert_eq!(
        items[2].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::Solid {
            color: eikogram::Color::new(0, 255, 0)
        })
    );
    assert!(items[2].paint.stroke.is_none());
    assert!(items[3].paint.fill.is_some());
    // OffsetClipRgn defines a third clip shifted by x=5.
    let Item::DefineClip(third_clip) = drawing.items.last().unwrap() else {
        panic!("expected the offset clip");
    };
    assert_eq!(third_clip.id, 1622650073);
    let eikogram::ClipShape::Bounds(geometry) = &third_clip.shape else {
        panic!("expected bounds clip");
    };
    assert_eq!(geometry.segments[0], Segment::MoveTo { x: 15.0, y: 10.0 });
}

#[test]
fn exclude_clip_and_invert_region_are_loud() {
    let bytes = Wmf::new()
        .record(
            0x06ff,
            &region_body((0, 0, 10, 10), &[(0, 10, vec![(0, 10)])]),
        )
        .record(0x012a, &u16s(&[0])) // InvertRegion 0
        .record(0x0415, &words(&[50, 50, 10, 10])) // ExcludeClipRect
        .placeable((0, 0, 100, 100), 1440);
    let (_drawing, loss) = play(&bytes);
    let codes = last_loss_codes(&loss);
    assert_eq!(
        codes,
        vec![
            LOSS_REGION_INVERT_UNSUPPORTED,
            eikogram_emf::eikogram::wmf::LOSS_CLIP_EXCLUDE_UNSUPPORTED
        ]
    );
}

// ---------------------------------------------------------------------------
// Raster records
// ---------------------------------------------------------------------------

#[test]
fn bitblt_dibbitblt_and_stretchblt_lower_to_images_and_patblt_to_shapes() {
    let green = 0x0000_FF00;
    let bytes = Wmf::new()
        .record(
            0x0940,
            &bitblt_body(0x00CC_0020, (0, 0), (1, 1), (20, 10), &dib_core()),
        )
        .record(
            0x0b23,
            &stretch_body(0x00CC_0020, (0, 0, 1, 1), (40, 30, 7, 5), &bitmap16()),
        )
        .record(0x02fc, &brush_body(0, green, 0)) // brush 0
        .record(0x012d, &u16s(&[0]))
        .record(0x061d, &{
            let mut body = 0x00F0_0021u32.to_le_bytes().to_vec();
            body.extend_from_slice(&words(&[20, 10, 5, 5]));
            body
        }) // PatBlt PATCOPY at (5,5) 10x20
        .record(0x061d, &{
            let mut body = 0x0000_0042u32.to_le_bytes().to_vec();
            body.extend_from_slice(&words(&[5, 5, 60, 60]));
            body
        }) // BLACKNESS
        .record(0x041f, &{
            let mut body = 0x00FF_0000u32.to_le_bytes().to_vec(); // blue
            body.extend_from_slice(&words(&[4, 3]));
            body
        }) // SetPixel (3,4)
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 5);
    let DrawBody::Image(first) = &items[0].body else {
        panic!("expected an image");
    };
    assert_eq!(
        &first.raster.payload[..8],
        &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]
    );
    assert_eq!(
        first.arrangement,
        ImageArrangement::Calibrated {
            width: 1.0,
            height: 1.0,
            x: 20.0,
            y: 10.0,
        }
    );
    let DrawBody::Image(second) = &items[1].body else {
        panic!("expected an image");
    };
    assert_eq!(
        second.arrangement,
        ImageArrangement::Calibrated {
            width: 7.0,
            height: 5.0,
            x: 40.0,
            y: 30.0,
        }
    );
    assert_eq!(
        items[2].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 5.0,
                y: 5.0,
                width: 10.0,
                height: 20.0,
            },
        })
    );
    assert_eq!(
        items[2].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::Solid {
            color: eikogram::Color::new(0, 255, 0)
        })
    );
    assert!(items[2].paint.stroke.is_none());
    assert_eq!(
        items[3].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::Solid {
            color: eikogram::Color::black()
        })
    );
    assert_eq!(
        items[4].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 3.0,
                y: 4.0,
                width: 1.0,
                height: 1.0,
            },
        })
    );
    assert_eq!(
        items[4].paint.fill.as_ref().map(|fill| &fill.style),
        Some(&FillStyle::Solid {
            color: eikogram::Color::new(0, 0, 255)
        })
    );
}

#[test]
fn setdibtodev_with_a_selected_palette_and_absent_source_losses() {
    let bytes = Wmf::new()
        .record(0x00f7, &{
            let mut body = u16s(&[0x0300, 2]);
            body.extend_from_slice(&[255, 0, 0, 0, 0, 0, 255, 0]);
            body
        }) // CreatePalette 2 entries: red, blue
        .record(0x0234, &u16s(&[0])) // SelectPalette 0
        .record(0x0d33, &{
            let mut body = u16s(&[2, 1, 0, 0, 0, 1, 1, 60, 70]);
            body.extend_from_slice(&dib_info_no_table(1));
            body
        })
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&drawing);
    assert_eq!(items.len(), 1);
    let DrawBody::Image(image) = &items[0].body else {
        panic!("expected an image");
    };
    assert_eq!(
        image.arrangement,
        ImageArrangement::Calibrated {
            width: 1.0,
            height: 1.0,
            x: 70.0,
            y: 60.0,
        }
    );
}

// ---------------------------------------------------------------------------
// Losses, failures and the projection trait
// ---------------------------------------------------------------------------

#[test]
fn unsupported_and_malformed_records_are_recorded_in_order() {
    let mut patblt_bad = 0x0055_0009u32.to_le_bytes().to_vec(); // DSTINVERT
    patblt_bad.extend_from_slice(&words(&[1, 1, 0, 0]));
    let mut flood_fill = 0x00FF_00FFu32.to_le_bytes().to_vec();
    flood_fill.extend_from_slice(&words(&[1, 2]));
    let bytes = Wmf::new()
        .record(0xfefe, &[0xaa, 0xbb]) // unknown function
        .record(0x0626, &u16s(&[0x0001, 0])) // Escape
        .record(0x0103, &u16s(&[99])) // unknown SetMapMode
        .record(0x012d, &u16s(&[7])) // SelectObject missing
        .record(0x0419, &flood_fill) // FloodFill
        .record(0x0104, &u16s(&[0x0007])) // SetRop2 XOR
        .record(0x0106, &u16s(&[2])) // SetPolyFillMode winding
        .record(0x0149, &u16s(&[1, 0])) // SetLayout RTL
        .record(0x02fa, &pen_body(7, 1, 0)) // unsupported pen style
        .record(0x02fc, &brush_body(5, 0, 0)) // unsupported brush style
        .record(0x0108, &u16s(&[3])) // SetTextCharExtra
        .record(0x01f0, &u16s(&[9])) // DeleteObject missing
        .record(0x02fa, &[0, 0]) // malformed CreatePenIndirect
        .record(0x061d, &patblt_bad)
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play_recovering(&bytes);
    assert!(draws(&drawing).is_empty());
    let codes = last_loss_codes(&loss);
    assert_eq!(
        codes,
        vec![
            LOSS_RECORD_UNSUPPORTED,
            LOSS_ESCAPE_UNSUPPORTED,
            LOSS_MAP_MODE_UNSUPPORTED,
            LOSS_OBJECT_INVALID,
            LOSS_FLOOD_FILL_UNSUPPORTED,
            LOSS_ROP2_UNSUPPORTED,
            LOSS_POLY_FILL_MODE_UNSUPPORTED,
            LOSS_LAYOUT_UNSUPPORTED,
            LOSS_PEN_STYLE_UNSUPPORTED,
            LOSS_BRUSH_STYLE_UNSUPPORTED,
            LOSS_TEXT_SPACING,
            LOSS_OBJECT_INVALID,
            LOSS_RECORD_MALFORMED,
            LOSS_RASTER_OP_UNSUPPORTED,
        ]
    );
}

#[test]
fn absent_bitmap_source_and_unsupported_dib_are_loud() {
    // An absent-source BitBlt: the high function byte carries the body word
    // count.
    let mut absent_body = 0x00CC_0020u32.to_le_bytes().to_vec();
    absent_body.extend_from_slice(&words(&[0, 0, 0xa5b6u16 as i16, 1, 1, 10, 10]));
    let absent_function = 0x0922u16 | (((absent_body.len() / 2) as u16) << 8);
    let bad_dib = dib_info_no_table(0);
    let mut bad_dib_body = u16s(&[0, 1, 0, 0, 0, 1, 1, 10, 10]);
    bad_dib_body[0..2].copy_from_slice(&2u16.to_le_bytes()); // DIB_PAL_INDICES, no palette
    bad_dib_body.extend_from_slice(&bad_dib);
    let bytes = Wmf::new()
        .record(absent_function, &absent_body)
        .record(0x0d33, &bad_dib_body)
        .placeable((0, 0, 100, 100), 1440);
    let (drawing, loss) = play(&bytes);
    assert!(draws(&drawing).is_empty());
    let codes = last_loss_codes(&loss);
    assert_eq!(
        codes,
        vec![
            LOSS_BITMAP_SOURCE_ABSENT,
            eikogram_emf::eikogram::wmf::LOSS_PALETTE_MISSING
        ]
    );
    // A truncated DIB is reported as unsupported.
    let mut truncated = dib_core();
    truncated.truncate(20);
    let mut body = u16s(&[0, 1, 0, 0, 0, 1, 1, 10, 10]);
    body.extend_from_slice(&truncated);
    let bytes = Wmf::new()
        .record(0x0d33, &body)
        .placeable((0, 0, 100, 100), 1440);
    let (_drawing, loss) = play(&bytes);
    assert_eq!(last_loss_codes(&loss), vec![LOSS_DIB_UNSUPPORTED]);
}

#[test]
fn object_table_full_is_loud() {
    let bytes = Wmf::new()
        .with_objects(0)
        .record(0x02fa, &pen_body(0, 1, 0))
        .placeable((0, 0, 100, 100), 1440);
    let (_drawing, loss) = play_recovering(&bytes);
    assert_eq!(last_loss_codes(&loss), vec![LOSS_OBJECT_TABLE_FULL]);
}

#[test]
fn standard_only_metafiles_use_content_bounds_and_empty_or_broken_streams_fail() {
    let standard = Wmf::new()
        .record(0x041b, &rect_body(10, 20, 110, 70))
        .standard();
    let (drawing, loss) = play(&standard);
    assert!(loss.is_faithful(), "{loss}");
    assert_eq!(drawing.canvas.width, 100.0);
    assert_eq!(drawing.canvas.height, 50.0);
    assert_eq!(drawing.canvas.preamble.tx, -10.0);
    assert_eq!(drawing.canvas.preamble.ty, -20.0);
    assert_eq!(
        draws(&drawing)[0].body,
        DrawBody::Shape(eikogram::ShapeDraw {
            kind: ShapeKind::Rect {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 50.0,
            },
        })
    );

    let empty = Wmf::new().standard();
    assert!(matches!(
        playback(&parse(&empty)),
        Err(PlaybackFailure::Dimension(_))
    ));
    let degenerate = Wmf::new()
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .placeable((10, 10, 10, 50), 1440);
    assert!(matches!(
        playback(&parse(&degenerate)),
        Err(PlaybackFailure::Dimension(_))
    ));
    // A stream cut before EOF is a decode failure, not a partial drawing.
    let mut truncated = standard.clone();
    truncated.truncate(standard.len() - 5);
    let document = wmf::parse(&truncated, &ParseLimits::default()).expect("recover");
    assert!(matches!(
        playback(&document),
        Err(PlaybackFailure::Decode(_))
    ));
}

#[test]
fn to_drawing_is_faithful_only_without_losses() {
    let clean = Wmf::new()
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .placeable((0, 0, 100, 100), 1440);
    let document = parse(&clean);
    let drawing = document.to_drawing().expect("faithful projection");
    assert_eq!(draws(&drawing).len(), 1);

    let lossy = Wmf::new()
        .record(0xfefe, &[0xaa, 0xbb])
        .record(0x041b, &rect_body(0, 0, 10, 10))
        .placeable((0, 0, 100, 100), 1440);
    let document = parse(&lossy);
    let loss = document.to_drawing().expect_err("lossy projection");
    assert_eq!(last_loss_codes(&loss), vec![LOSS_RECORD_UNSUPPORTED]);

    let mut broken = clean.clone();
    broken.truncate(clean.len() - 6);
    let document = wmf::parse(&broken, &ParseLimits::default()).expect("recover");
    let loss = document.to_drawing().expect_err("broken framing");
    assert_eq!(last_loss_codes(&loss), vec!["wmf-playback"]);
}

#[test]
fn playback_is_deterministic() {
    let bytes = Wmf::new()
        .record(
            0x06ff,
            &region_body((0, 0, 40, 20), &[(0, 20, vec![(0, 40)])]),
        )
        .record(0x012c, &u16s(&[0]))
        .record(0x0416, &words(&[50, 50, 10, 10]))
        .record(0x041b, &rect_body(0, 0, 50, 50))
        .record(
            0x0a32,
            &ext_text_out_body(0, 0, 0x2, Some((0, 0, 10, 10)), b"x", None),
        )
        .record(
            0x0b23,
            &stretch_body(0x00CC_0020, (0, 0, 1, 1), (0, 0, 1, 1), &bitmap16()),
        )
        .placeable((0, 0, 100, 100), 1440);
    let first = playback(&parse(&bytes)).expect("first playback");
    let second = playback(&parse(&bytes)).expect("second playback");
    assert_eq!(first, second);
}
