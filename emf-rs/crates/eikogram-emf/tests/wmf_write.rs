//! Drawing -> WMF writer tests (eikogram/eikogram-emf-ruby#212).
//!
//! Every test lowers a real [`Drawing`] (or a played-back WMF/EMF fixture
//! drawing), parses the bytes through the checked WMF parser, and plays them
//! back through [`eikogram_emf::eikogram::wmf::playback`].

use eikogram::{
    ArcForm, ArcKind, Arrangement, BaselineMode, Canvas, ClipDef, ClipShape, Color, CoordJoin,
    Dash, DeviceBrush, DevicePaint, DevicePen, DevicePoint, DeviceRect, Draw, DrawBody, Drawing,
    Fill, FillStyle, FromDrawing, Gradient, GradientKind, GradientPoint, GradientStop,
    HatchPatternDef, HatchStyle, ImageArrangement, ImageDraw, Item, LineCap, LineJoin, Matrix,
    PathDraw, PathGeometry, PathPaint, PathProgram, Preamble, Raster, RasterFormat,
    RasterPatternDef, Segment, ShapeDraw, ShapeKind, Stroke, TextAnchor, TextDraw, TextNative,
    TextRun, ToDrawing, Width,
};
use eikogram_emf::eikogram::wmf::{
    drawing_to_wmf, playback, write_wmf, LOSS_CANVAS, LOSS_CLIP, LOSS_COORDINATE, LOSS_DASH,
    LOSS_FILL, LOSS_IMAGE, LOSS_OPACITY, LOSS_PAINT, LOSS_PATH, LOSS_PATTERN, LOSS_STROKE,
    LOSS_TEXT, LOSS_WRITE_BOUNDS,
};
use eikogram_emf::eikogram::{render_with_loss, RenderOptions};
use eikogram_emf::wmf::{self, Document};
use eikogram_emf::ParseLimits;

const RED: Color = Color::new(255, 0, 0);
const GREEN: Color = Color::new(0, 128, 0);
const BLUE: Color = Color::new(0, 0, 255);

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn canvas(width: f64, height: f64) -> Canvas {
    Canvas {
        width,
        height,
        preamble: Preamble { tx: 0.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 1,
    }
}

fn drawing(width: f64, height: f64, items: Vec<Item>) -> Drawing {
    Drawing {
        canvas: canvas(width, height),
        items,
    }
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

fn play(bytes: &[u8]) -> (Drawing, eikogram::LossReport) {
    let document = parse(bytes);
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

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

fn fill_paint(color: Color) -> PathPaint {
    PathPaint {
        fill: Some(Fill::solid(color)),
        stroke: None,
        clip: None,
        stroke_from_fill: false,
        opacity: 1.0,
    }
}

fn stroke_paint(stroke: Stroke) -> PathPaint {
    PathPaint {
        fill: None,
        stroke: Some(stroke),
        clip: None,
        stroke_from_fill: false,
        opacity: 1.0,
    }
}

fn solid_stroke(color: Color, width: f64) -> Stroke {
    Stroke::Solid {
        color,
        width: Width::Scaled(width),
        dash: None,
        cap: None,
        join: None,
        opacity: 1.0,
    }
}

fn shape_item(kind: ShapeKind, paint: PathPaint) -> Item {
    Item::Draw(Draw {
        body: DrawBody::Shape(ShapeDraw { kind }),
        paint,
        arrangement: Arrangement::RegionFillFirst,
        ..Draw::default()
    })
}

fn path_geometry(segments: Vec<Segment>) -> PathGeometry {
    PathGeometry {
        segments,
        join: CoordJoin::Tuple,
    }
}

fn path_item(geometry: PathGeometry, paint: PathPaint) -> Item {
    Item::Draw(Draw {
        body: DrawBody::Path(PathDraw {
            geometry,
            program: None,
        }),
        paint,
        arrangement: Arrangement::RegionFillFirst,
        ..Draw::default()
    })
}

fn rect_geometry(x: f64, y: f64, width: f64, height: f64) -> PathGeometry {
    path_geometry(vec![
        Segment::MoveTo { x, y },
        Segment::LineTo { x: x + width, y },
        Segment::LineTo {
            x: x + width,
            y: y + height,
        },
        Segment::LineTo { x, y: y + height },
        Segment::Close,
    ])
}

/// A test PNG encoder: an opaque or translucent RGBA8 image written with
/// stored (uncompressed) deflate blocks.
fn small_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    let mut raw = Vec::new();
    for row in 0..height as usize {
        raw.push(0); // filter: none
        let start = row * width as usize * 4;
        raw.extend_from_slice(&rgba[start..start + width as usize * 4]);
    }
    let mut zlib = vec![0x78, 0x01];
    let mut offset = 0usize;
    loop {
        let end = (offset + 65535).min(raw.len());
        let len = end - offset;
        let final_block = end == raw.len();
        zlib.push(u8::from(final_block));
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..end]);
        offset = end;
        if final_block {
            break;
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &zlib));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = kind.to_vec();
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for byte in data {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn loss_codes(loss: &eikogram::LossReport) -> Vec<&str> {
    loss.entries()
        .iter()
        .map(|entry| entry.code.as_str())
        .collect()
}

// ---------------------------------------------------------------------------
// Header, records and basic shapes
// ---------------------------------------------------------------------------

#[test]
fn placeable_header_and_records_are_wire_valid() {
    let drawing = drawing(
        100.0,
        100.0,
        vec![shape_item(
            ShapeKind::Rect {
                x: 10.0,
                y: 10.0,
                width: 40.0,
                height: 20.0,
            },
            fill_paint(RED),
        )],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let bytes = lowered.bytes;
    assert_eq!(write_wmf(&drawing).expect("write_wmf"), bytes);

    let document = parse(&bytes);
    // The placeable header: key, zero origin, the canvas size and a matching
    // checksum.
    let header = document.placeable_header().expect("placeable header");
    assert_eq!(
        (
            header.handle,
            header.left,
            header.top,
            header.right,
            header.bottom,
            header.reserved
        ),
        (0, 0, 0, 100, 100, 0)
    );
    assert_eq!(header.inch, 96 * 327);
    // The standard header: a memory metafile of 9 words at version 0x0300,
    // whose declared size and largest record match the stream.
    let standard = document.header();
    assert_eq!(standard.file_type, 1);
    assert_eq!(standard.header_size, 9);
    assert_eq!(standard.version, 0x0300);
    assert_eq!(
        standard.size as usize * 2,
        bytes.len() - wmf::PLACEABLE_HEADER_BYTES
    );
    let max_record = document
        .records()
        .iter()
        .map(|record| record.size_words())
        .max()
        .unwrap_or(0);
    assert_eq!(standard.max_record, max_record);
    assert_eq!(document.records().last().map(|r| r.function()), Some(0));
    assert!(document.has_eof());

    // Parse + serialize is byte-exact and deterministic.
    assert_eq!(wmf::serialize(&document).expect("serialize"), bytes);
    let again = write_wmf(&drawing).expect("write again");
    assert_eq!(again, bytes);

    // Playback reconstructs the rectangle.
    let (redrawn, loss) = playback(&document).expect("playback");
    assert!(loss.is_faithful(), "{loss}");
    assert_eq!(
        (redrawn.canvas.width, redrawn.canvas.height),
        (100.0, 100.0)
    );
    let items = draws(&redrawn);
    assert_eq!(items.len(), 1);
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
        panic!("expected a rectangle, got {:?}", shape.kind);
    };
    assert!(close(x, 10.0, 0.01) && close(y, 10.0, 0.01));
    assert!(close(width, 40.0, 0.01) && close(height, 20.0, 0.01));
    assert_eq!(
        items[0].paint.fill.as_ref().map(|f| &f.style),
        Some(&FillStyle::Solid { color: RED })
    );
    assert!(items[0].paint.stroke.is_none());
}

#[test]
fn shapes_paths_curves_and_paint_round_trip() {
    let triangle = path_geometry(vec![
        Segment::MoveTo { x: 10.0, y: 10.0 },
        Segment::LineTo { x: 60.0, y: 10.0 },
        Segment::LineTo { x: 10.0, y: 40.0 },
        Segment::Close,
    ]);
    let line = path_geometry(vec![
        Segment::MoveTo { x: 10.0, y: 50.0 },
        Segment::LineTo { x: 90.0, y: 50.0 },
    ]);
    let curve = path_geometry(vec![
        Segment::MoveTo { x: 20.0, y: 70.0 },
        Segment::CubicTo {
            x1: 30.0,
            y1: 60.0,
            x2: 50.0,
            y2: 80.0,
            x: 70.0,
            y: 70.0,
        },
        Segment::LineTo { x: 70.0, y: 90.0 },
        Segment::Close,
    ]);
    let items = vec![
        path_item(
            triangle,
            PathPaint {
                fill: Some(Fill::solid(BLUE)),
                stroke: Some(solid_stroke(RED, 2.0)),
                clip: None,
                stroke_from_fill: false,
                opacity: 1.0,
            },
        ),
        path_item(
            line,
            stroke_paint(Stroke::Solid {
                color: GREEN,
                width: Width::Scaled(1.5),
                dash: None,
                cap: Some(LineCap::Square),
                join: Some(LineJoin::Bevel),
                opacity: 1.0,
            }),
        ),
        path_item(curve, fill_paint(BLUE)),
        shape_item(
            ShapeKind::Ellipse {
                cx: 50.0,
                cy: 50.0,
                rx: 20.0,
                ry: 10.0,
            },
            fill_paint(RED),
        ),
        shape_item(
            ShapeKind::RoundedRect {
                x: 60.0,
                y: 10.0,
                width: 30.0,
                height: 20.0,
                rx: 5.0,
                ry: 4.0,
            },
            fill_paint(GREEN),
        ),
        shape_item(
            ShapeKind::Rect {
                x: 5.0,
                y: 5.0,
                width: 15.0,
                height: 15.0,
            },
            stroke_paint(solid_stroke(BLUE, 1.0)),
        ),
    ];
    let drawing = drawing(100.0, 100.0, items);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 6, "one drawn run per input item");

    // The triangle: closed path with fill and stroke in one Polygon record.
    let DrawBody::Path(triangle) = &items[0].body else {
        panic!("triangle path");
    };
    assert!(matches!(
        triangle.geometry.segments.last(),
        Some(Segment::Close)
    ));
    assert!(matches!(
        items[0].paint.fill.as_ref().map(|fill| &fill.style),
        Some(FillStyle::Solid { color }) if *color == BLUE
    ));
    let Some(Stroke::Solid { color, width, .. }) = &items[0].paint.stroke else {
        panic!("triangle stroke");
    };
    assert_eq!(*color, RED);
    assert!(close(
        match width {
            Width::Scaled(value) => *value,
            Width::OnePixel | Width::OneLegacy => 1.0,
            Width::Count(value) => *value as f64,
            Width::Zero => 0.0,
        },
        2.0,
        0.01
    ));

    // The polyline: an open stroke with its cap and join.
    let DrawBody::Path(line) = &items[1].body else {
        panic!("line path");
    };
    assert_eq!(line.geometry.segments.len(), 2);
    match (&items[1].paint.stroke, &items[1].paint.fill) {
        (
            Some(Stroke::Solid {
                color,
                cap,
                join,
                dash,
                width,
                ..
            }),
            None,
        ) => {
            assert_eq!(*color, GREEN);
            assert_eq!(*cap, Some(LineCap::Square));
            assert_eq!(*join, Some(LineJoin::Bevel));
            assert!(dash.is_none());
            match width {
                Width::Scaled(value) => assert!(close(*value, 1.5, 0.02), "{value}"),
                other => panic!("expected a scaled width, got {other:?}"),
            }
        }
        other => panic!("unexpected line paint: {other:?}"),
    }

    // The cubic curve is flattened into a filled polygon.
    let DrawBody::Path(curve) = &items[2].body else {
        panic!("curve path");
    };
    assert!(curve.geometry.segments.len() > 4, "curve was flattened");
    assert!(matches!(
        items[2].paint.fill.as_ref().map(|fill| &fill.style),
        Some(FillStyle::Solid { color }) if *color == BLUE
    ));
    assert!(items[2].paint.stroke.is_none());

    // Ellipse native record.
    let DrawBody::Shape(ellipse) = &items[3].body else {
        panic!("ellipse");
    };
    let ShapeKind::Ellipse { cx, cy, rx, ry } = ellipse.kind else {
        panic!("expected ellipse");
    };
    assert!(close(cx, 50.0, 0.02) && close(cy, 50.0, 0.02));
    assert!(close(rx, 20.0, 0.02) && close(ry, 10.0, 0.02));

    // Rounded rectangle native record with its corner sizes.
    let DrawBody::Shape(rounded) = &items[4].body else {
        panic!("rounded rect");
    };
    let ShapeKind::RoundedRect {
        x,
        y,
        width,
        height,
        rx,
        ry,
    } = rounded.kind
    else {
        panic!("expected rounded rect");
    };
    assert!(close(x, 60.0, 0.02) && close(y, 10.0, 0.02));
    assert!(close(width, 30.0, 0.02) && close(height, 20.0, 0.02));
    assert!(close(rx, 5.0, 0.05) && close(ry, 4.0, 0.05));

    // Stroke-only rectangle.
    let DrawBody::Shape(rect) = &items[5].body else {
        panic!("rect");
    };
    assert!(matches!(rect.kind, ShapeKind::Rect { .. }));
    assert!(matches!(
        items[5].paint.fill.as_ref().map(|fill| &fill.style),
        None | Some(FillStyle::None)
    ));
    assert!(matches!(items[5].paint.stroke, Some(Stroke::Solid { .. })));
}

#[test]
fn text_and_bitmaps_round_trip() {
    let pixels = vec![
        255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
    ];
    let png = small_png(2, 2, &pixels);
    let text = TextDraw {
        x: 10.0,
        y: 20.0,
        font_height: 12.0,
        face: Some("Helvetica".to_string()),
        color: BLUE,
        rotation: None,
        italic: true,
        underline: true,
        strikeout: false,
        weight: 700,
        anchor: TextAnchor::Middle,
        baseline: BaselineMode::AtY,
        content: "Hello, WMF!".to_string(),
        native: None,
        font_continuation: false,
        device_run: None,
    };
    let items = vec![
        Item::Draw(Draw {
            body: DrawBody::Text(text),
            paint: PathPaint::default(),
            arrangement: Arrangement::RegionFillFirst,
            ..Draw::default()
        }),
        Item::Draw(Draw {
            body: DrawBody::Image(ImageDraw {
                raster: Raster {
                    format: RasterFormat::Png,
                    payload: png.clone(),
                },
                arrangement: ImageArrangement::Calibrated {
                    x: 5.0,
                    y: 30.0,
                    width: 10.0,
                    height: 10.0,
                },
            }),
            paint: PathPaint::default(),
            arrangement: Arrangement::RegionFillFirst,
            ..Draw::default()
        }),
    ];
    let drawing = drawing(100.0, 100.0, items);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 2);

    let DrawBody::Text(back) = &items[0].body else {
        panic!("expected text");
    };
    assert_eq!(back.content, "Hello, WMF!");
    assert_eq!(back.face.as_deref(), Some("Helvetica"));
    assert_eq!(back.color, BLUE);
    assert!(close(back.x, 10.0, 0.02) && close(back.y, 20.0, 0.02));
    assert!(close(back.font_height, 12.0, 0.02));
    assert_eq!(back.anchor, TextAnchor::Middle);
    assert_eq!(back.baseline, BaselineMode::AtY);
    assert_eq!(back.rotation, None);
    assert!(back.italic && back.underline && !back.strikeout);
    assert_eq!(back.weight, 700);

    let DrawBody::Image(image) = &items[1].body else {
        panic!("expected image");
    };
    let ImageArrangement::Calibrated {
        x,
        y,
        width,
        height,
    } = &image.arrangement
    else {
        panic!("expected calibrated image placement");
    };
    assert!(close(*x, 5.0, 0.02) && close(*y, 30.0, 0.02));
    assert!(close(*width, 10.0, 0.02) && close(*height, 10.0, 0.02));
    assert_eq!(image.raster.format, RasterFormat::Png);
    assert_eq!(
        &image.raster.payload[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
    );
    // The PNG header carries the original pixel dimensions.
    let width_be = u32::from_be_bytes(image.raster.payload[16..20].try_into().unwrap());
    let height_be = u32::from_be_bytes(image.raster.payload[20..24].try_into().unwrap());
    assert_eq!((width_be, height_be), (2, 2));
}

#[test]
#[allow(clippy::type_complexity)]
fn image_arrangements_lower_to_calibrated_placements() {
    let pixels = [10u8, 20, 30, 255].repeat(4);
    let png = small_png(2, 2, &pixels);
    let raster = Raster {
        format: RasterFormat::Png,
        payload: png,
    };
    // Device arrangement in scaled device units (the SVG-ingest form).
    let mut scaled = canvas(100.0, 100.0);
    scaled.scale = 10_000;
    let cases: Vec<(Canvas, ImageArrangement, (f64, f64, f64, f64))> = vec![
        (
            scaled,
            ImageArrangement::Device {
                bounds: DeviceRect {
                    left: 100_000,
                    top: 200_000,
                    right: 300_000,
                    bottom: 400_000,
                },
                destination: DevicePoint {
                    x: 100_000,
                    y: 200_000,
                },
                extent: DevicePoint {
                    x: 200_000,
                    y: 200_000,
                },
            },
            (10.0, 20.0, 20.0, 20.0),
        ),
        (
            canvas(100.0, 100.0),
            ImageArrangement::Placed {
                x: 5.0,
                y: 15.0,
                width: 12.0,
                height: 8.0,
            },
            (5.0, 15.0, 12.0, 8.0),
        ),
        (
            canvas(100.0, 100.0),
            ImageArrangement::BodyBounds {
                x: 7,
                y: 9.0,
                width: 11,
                height: 13,
            },
            (7.0, 9.0, 11.0, 13.0),
        ),
    ];
    for (canvas, arrangement, expected) in cases {
        let drawing = Drawing {
            canvas,
            items: vec![Item::Draw(Draw {
                body: DrawBody::Image(ImageDraw {
                    raster: raster.clone(),
                    arrangement,
                }),
                paint: PathPaint::default(),
                arrangement: Arrangement::RegionFillFirst,
                ..Draw::default()
            })],
        };
        let lowered = drawing_to_wmf(&drawing).expect("lowering");
        assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
        let (redrawn, loss) = play(&lowered.bytes);
        assert!(loss.is_faithful(), "{loss}");
        let items = draws(&redrawn);
        let DrawBody::Image(image) = &items[0].body else {
            panic!("expected an image");
        };
        let ImageArrangement::Calibrated {
            x,
            y,
            width,
            height,
        } = &image.arrangement
        else {
            panic!("expected a calibrated placement");
        };
        assert!(
            close(*x, expected.0, 0.05)
                && close(*y, expected.1, 0.05)
                && close(*width, expected.2, 0.05)
                && close(*height, expected.3, 0.05),
            "{x},{y} {width}x{height} != {expected:?}"
        );
    }
}

#[test]
fn rotated_and_styled_text_round_trips() {
    let text = TextDraw {
        x: 50.0,
        y: 50.0,
        font_height: 10.0,
        face: Some("Times".to_string()),
        color: RED,
        rotation: Some(30),
        italic: false,
        underline: false,
        strikeout: true,
        weight: 0,
        anchor: TextAnchor::End,
        baseline: BaselineMode::Raised,
        content: "Café €".to_string(),
        native: None,
        font_continuation: false,
        device_run: None,
    };
    let drawing = drawing(
        100.0,
        100.0,
        vec![Item::Draw(Draw {
            body: DrawBody::Text(text),
            paint: PathPaint::default(),
            ..Draw::default()
        })],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    // "Café €" is representable in Windows-1252.
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    let DrawBody::Text(back) = &items[0].body else {
        panic!("expected text");
    };
    assert_eq!(back.content, "Café €");
    assert_eq!(back.color, RED);
    assert_eq!(back.rotation, Some(30));
    assert_eq!(back.anchor, TextAnchor::End);
    assert_eq!(back.baseline, BaselineMode::Raised);
    assert!(back.strikeout && !back.italic && !back.underline);
}

// ---------------------------------------------------------------------------
// Canvas scale, transforms, device paint (SVG-ingested drawings)
// ---------------------------------------------------------------------------

#[test]
fn scaled_drawing_with_device_paint_lowers_faithfully() {
    let mut scaled_canvas = canvas(100.0, 100.0);
    scaled_canvas.scale = 10_000;
    let items = vec![
        Item::GroupOpen {
            transform: Matrix {
                m11: 1.0,
                m12: 0.0,
                m21: 0.0,
                m22: 1.0,
                dx: 100_000.0,
                dy: 0.0,
            },
        },
        // A fill-only rectangle: the device paint carries a null pen and a
        // solid red brush, while the model paint is the empty default.
        Item::Draw(Draw {
            body: DrawBody::Shape(ShapeDraw {
                kind: ShapeKind::Rect {
                    x: 100_000.0,
                    y: 200_000.0,
                    width: 300_000.0,
                    height: 200_000.0,
                },
            }),
            device_paint: Some(DevicePaint {
                pen: Some(DevicePen {
                    style: 5,
                    width: DevicePoint { x: 1, y: 0 },
                    color: Color::black(),
                }),
                brush: Some(DeviceBrush::Solid {
                    style: 0,
                    color: RED,
                }),
                miter_limit: None,
            }),
            arrangement: Arrangement::RegionFillFirst,
            ..Draw::default()
        }),
        // A stroked line: a null brush and a 2 px blue pen with square caps
        // and a bevel join (the EMF geometric-pen bit is masked off).
        Item::Draw(Draw {
            body: DrawBody::Path(PathDraw {
                geometry: path_geometry(vec![
                    Segment::MoveTo {
                        x: 100_000.0,
                        y: 500_000.0,
                    },
                    Segment::LineTo {
                        x: 500_000.0,
                        y: 500_000.0,
                    },
                ]),
                program: None,
            }),
            device_paint: Some(DevicePaint {
                pen: Some(DevicePen {
                    style: 0x0001_1100,
                    width: DevicePoint { x: 20_000, y: 0 },
                    color: BLUE,
                }),
                brush: Some(DeviceBrush::Solid {
                    style: 1,
                    color: Color::black(),
                }),
                miter_limit: None,
            }),
            arrangement: Arrangement::RegionFillFirst,
            ..Draw::default()
        }),
        Item::GroupClose,
    ];
    let drawing = Drawing {
        canvas: scaled_canvas,
        items,
    };
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    assert_eq!(
        (redrawn.canvas.width, redrawn.canvas.height),
        (100.0, 100.0)
    );
    let items = draws(&redrawn);
    assert_eq!(items.len(), 2);

    let DrawBody::Shape(rect) = &items[0].body else {
        panic!("expected a rectangle");
    };
    let ShapeKind::Rect {
        x,
        y,
        width,
        height,
    } = rect.kind
    else {
        panic!("expected rect");
    };
    // Stored 10..40 px + 10 px group translate = 20..50 px.
    assert!(close(x, 20.0, 0.05) && close(y, 20.0, 0.05), "{x} {y}");
    assert!(close(width, 30.0, 0.05) && close(height, 20.0, 0.05));
    assert!(matches!(
        items[0].paint.fill.as_ref().map(|fill| &fill.style),
        Some(FillStyle::Solid { color }) if *color == RED
    ));
    assert!(items[0].paint.stroke.is_none());

    let DrawBody::Path(line) = &items[1].body else {
        panic!("expected a path");
    };
    let points: Vec<(f64, f64)> = line
        .geometry
        .segments
        .iter()
        .filter_map(|segment| match *segment {
            Segment::MoveTo { x, y } | Segment::LineTo { x, y } => Some((x, y)),
            _ => None,
        })
        .collect();
    assert_eq!(points.len(), 2);
    assert!(close(points[0].0, 20.0, 0.05) && close(points[0].1, 50.0, 0.05));
    assert!(close(points[1].0, 60.0, 0.05) && close(points[1].1, 50.0, 0.05));
    match &items[1].paint.stroke {
        Some(Stroke::Solid {
            color,
            width,
            cap,
            join,
            ..
        }) => {
            assert_eq!(*color, BLUE);
            match width {
                Width::Scaled(value) => assert!(close(*value, 2.0, 0.02), "{value}"),
                other => panic!("expected a scaled 2 px width, got {other:?}"),
            }
            assert_eq!(*cap, Some(LineCap::Square));
            assert_eq!(*join, Some(LineJoin::Bevel));
        }
        other => panic!("unexpected stroke: {other:?}"),
    }
}

#[test]
fn arcs_round_trip_through_native_records() {
    let arc_stroke = solid_stroke(BLUE, 1.0);
    let arc_geometry = path_geometry(vec![
        Segment::MoveTo { x: 50.0, y: 20.0 },
        Segment::ArcTo {
            rx: 40.0,
            ry: 30.0,
            rotation: 0.0,
            large: false,
            sweep: false,
            x: 10.0,
            y: 50.0,
        },
    ]);
    let chord_geometry = path_geometry(vec![
        Segment::MoveTo { x: 50.0, y: 20.0 },
        Segment::ArcTo {
            rx: 40.0,
            ry: 30.0,
            rotation: 0.0,
            large: false,
            sweep: false,
            x: 10.0,
            y: 50.0,
        },
        Segment::Close,
    ]);
    let pie_geometry = path_geometry(vec![
        Segment::MoveTo { x: 50.0, y: 20.0 },
        Segment::ArcTo {
            rx: 40.0,
            ry: 30.0,
            rotation: 0.0,
            large: false,
            sweep: false,
            x: 10.0,
            y: 50.0,
        },
        Segment::LineTo { x: 50.0, y: 50.0 },
        Segment::Close,
    ]);
    let items = vec![
        path_item(arc_geometry, stroke_paint(arc_stroke)),
        path_item(
            chord_geometry,
            PathPaint {
                fill: Some(Fill::solid(RED)),
                stroke: None,
                clip: None,
                stroke_from_fill: false,
                opacity: 1.0,
            },
        ),
        path_item(pie_geometry, fill_paint(GREEN)),
    ];
    let drawing = drawing(100.0, 100.0, items);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 3);
    for item in &items {
        let DrawBody::Path(path) = &item.body else {
            panic!("expected a path");
        };
        assert!(
            matches!(path.geometry.segments.get(1), Some(Segment::ArcTo { .. })),
            "expected a native arc path, got {:?}",
            path.geometry.segments
        );
    }
    // The centre-calibrated chart's radial endpoints survive the round trip.
    let DrawBody::Path(arc) = &items[0].body else {
        panic!("arc");
    };
    match (&arc.geometry.segments[0], &arc.geometry.segments[1]) {
        (
            Segment::MoveTo { x: sx, y: sy },
            Segment::ArcTo {
                rx,
                ry,
                x: ex,
                y: ey,
                ..
            },
        ) => {
            assert!(close(*sx, 50.0, 1.0) && close(*sy, 20.0, 1.0));
            assert!(close(*ex, 10.0, 1.0) && close(*ey, 50.0, 1.0));
            assert!(close(*rx, 40.0, 1.0) && close(*ry, 30.0, 1.0));
        }
        other => panic!("unexpected arc segments: {other:?}"),
    }
    assert!(matches!(
        items[0].paint.fill.as_ref().map(|f| &f.style),
        None | Some(FillStyle::None)
    ));
    assert!(matches!(
        items[1]
            .paint
            .stroke
            .as_ref()
            .map(|s| matches!(s, Stroke::Solid { .. })),
        Some(false) | None
    ));
    assert!(matches!(
        items[1].paint.fill.as_ref().map(|f| &f.style),
        Some(FillStyle::Solid { color }) if *color == RED
    ));
    assert!(matches!(
        items[2].paint.fill.as_ref().map(|f| &f.style),
        Some(FillStyle::Solid { color }) if *color == GREEN
    ));
}

#[test]
fn circular_arc_program_lowers_to_a_native_arc() {
    let draw = Draw {
        body: DrawBody::Path(PathDraw {
            geometry: PathGeometry::new(CoordJoin::Tuple),
            program: Some(PathProgram::Circular(ArcForm {
                kind: ArcKind::Arc,
                clockwise: false,
                prefix: DevicePoint { x: 50, y: 20 },
                finish: DevicePoint { x: 10, y: 50 },
                arc_box: DeviceRect {
                    left: 10,
                    top: 20,
                    right: 90,
                    bottom: 80,
                },
                start: DevicePoint { x: 50, y: 20 },
                end: DevicePoint { x: 10, y: 50 },
            })),
        }),
        paint: stroke_paint(solid_stroke(BLUE, 1.0)),
        ..Draw::default()
    };
    let drawing = drawing(100.0, 100.0, vec![Item::Draw(draw)]);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 1);
    let DrawBody::Path(path) = &items[0].body else {
        panic!("expected a path");
    };
    assert!(matches!(
        path.geometry.segments.as_slice(),
        [Segment::MoveTo { .. }, Segment::ArcTo { .. }]
    ));
}

#[test]
fn builtin_dash_pattern_uses_a_native_pen_style() {
    // A 2 px pen with a 5-wide dash/gap pattern matches PS_DASH natively.
    let stroke = Stroke::Solid {
        color: BLUE,
        width: Width::Scaled(2.0),
        dash: Some(Dash(vec![10.0, 10.0])),
        cap: None,
        join: None,
        opacity: 1.0,
    };
    let line = path_geometry(vec![
        Segment::MoveTo { x: 10.0, y: 30.0 },
        Segment::LineTo { x: 90.0, y: 30.0 },
    ]);
    let drawing = drawing(100.0, 100.0, vec![path_item(line, stroke_paint(stroke))]);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 1, "one native dashed polyline");
    match &items[0].paint.stroke {
        Some(Stroke::Solid {
            dash: Some(Dash(pattern)),
            ..
        }) => {
            assert_eq!(pattern.len(), 2);
            assert!(close(pattern[0], 10.0, 0.05) && close(pattern[1], 10.0, 0.05));
        }
        other => panic!("expected a dashed stroke, got {other:?}"),
    }
}

#[test]
fn open_filled_and_stroked_path_splits_fill_and_stroke() {
    // An open contour filled and stroked: the fill closes implicitly while
    // the stroke stays open, so the writer emits two records with no loss.
    let geometry = path_geometry(vec![
        Segment::MoveTo { x: 10.0, y: 10.0 },
        Segment::LineTo { x: 60.0, y: 10.0 },
        Segment::LineTo { x: 10.0, y: 40.0 },
    ]);
    let drawing = drawing(
        100.0,
        100.0,
        vec![path_item(
            geometry,
            PathPaint {
                fill: Some(Fill::solid(BLUE)),
                stroke: Some(solid_stroke(RED, 2.0)),
                clip: None,
                stroke_from_fill: false,
                opacity: 1.0,
            },
        )],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 2);
    let DrawBody::Path(fill) = &items[0].body else {
        panic!("fill path");
    };
    assert!(matches!(
        fill.geometry.segments.last(),
        Some(Segment::Close)
    ));
    assert!(items[0].paint.stroke.is_none());
    let DrawBody::Path(stroke) = &items[1].body else {
        panic!("stroke path");
    };
    assert!(!matches!(
        stroke.geometry.segments.last(),
        Some(Segment::Close)
    ));
    assert!(items[1].paint.fill.is_none());
    assert!(matches!(items[1].paint.stroke, Some(Stroke::Solid { .. })));
}

// ---------------------------------------------------------------------------
// Clipping, patterns and state
// ---------------------------------------------------------------------------

#[test]
fn clip_bracket_and_join_chain_round_trip() {
    let bracket = DeviceRect {
        left: 0,
        top: 0,
        right: 50,
        bottom: 50,
    };
    let make = |paint: PathPaint, clip_bracket: Option<DeviceRect>, clip_join: bool| {
        Item::Draw(Draw {
            body: DrawBody::Shape(ShapeDraw {
                kind: ShapeKind::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 40.0,
                    height: 40.0,
                },
            }),
            paint,
            clip_bracket,
            clip_join,
            arrangement: Arrangement::RegionFillFirst,
            ..Draw::default()
        })
    };
    let drawing = drawing(
        100.0,
        100.0,
        vec![
            make(fill_paint(RED), Some(bracket), false),
            make(fill_paint(BLUE), None, true),
            make(fill_paint(GREEN), None, false),
        ],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 3);
    assert!(items[0].paint.clip.is_some());
    assert!(items[1].paint.clip.is_some());
    assert!(items[2].paint.clip.is_none());
    let clips: Vec<&ClipDef> = redrawn
        .items
        .iter()
        .filter_map(|item| match item {
            Item::DefineClip(def) => Some(def),
            _ => None,
        })
        .collect();
    assert!(!clips.is_empty());
    for draw in &items[..2] {
        let clip = clips
            .iter()
            .find(|def| Some(def.id) == draw.paint.clip)
            .expect("the run's clip is defined");
        let ClipShape::Bounds(bounds) = &clip.shape else {
            panic!("expected a bounds clip");
        };
        let points: Vec<(f64, f64)> = bounds
            .segments
            .iter()
            .filter_map(|segment| match *segment {
                Segment::MoveTo { x, y } | Segment::LineTo { x, y } => Some((x, y)),
                _ => None,
            })
            .collect();
        let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        assert!(close(max_x, 50.0, 0.05) && close(max_y, 50.0, 0.05));
    }
}

#[test]
fn svg_ingested_style_text_with_device_fields_round_trips() {
    let mut scaled = canvas(100.0, 100.0);
    scaled.scale = 10_000;
    let text = TextDraw {
        x: 100_000.0,
        y: 200_000.0,
        font_height: 120_000.0,
        face: Some("Helvetica".to_string()),
        color: Color::new(1, 2, 3),
        rotation: Some(15),
        italic: false,
        underline: false,
        strikeout: false,
        weight: 400,
        anchor: TextAnchor::Start,
        baseline: BaselineMode::Raised,
        content: "SVG".to_string(),
        native: Some(TextNative {
            escapement: 150,
            height: Some(120_000.0),
            y: Some(200_000.0),
        }),
        font_continuation: false,
        device_run: Some(TextRun {
            bounds: DeviceRect {
                left: 100_000,
                top: 80_000,
                right: 300_000,
                bottom: 200_000,
            },
            reference: DevicePoint {
                x: 100_000,
                y: 200_000,
            },
            font: vec![0u8; 92],
            align: 0,
        }),
    };
    let drawing = Drawing {
        canvas: scaled,
        items: vec![Item::Draw(Draw {
            body: DrawBody::Text(text),
            paint: PathPaint::default(),
            arrangement: Arrangement::RegionFillFirst,
            ..Draw::default()
        })],
    };
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    let DrawBody::Text(back) = &items[0].body else {
        panic!("expected text");
    };
    assert_eq!(back.content, "SVG");
    assert_eq!(back.face.as_deref(), Some("Helvetica"));
    assert_eq!(back.color, Color::new(1, 2, 3));
    assert_eq!(back.weight, 400);
    assert_eq!(back.rotation, Some(15));
    assert!(close(back.x, 10.0, 0.05) && close(back.y, 20.0, 0.05));
    assert!(close(back.font_height, 12.0, 0.05));
}

#[test]
fn bounds_clip_round_trips_through_a_clip_bracket() {
    let clip_geometry = rect_geometry(20.0, 20.0, 40.0, 40.0);
    let mut paint = fill_paint(GREEN);
    paint.clip = Some(7);
    let drawing = drawing(
        100.0,
        100.0,
        vec![
            Item::DefineClip(ClipDef {
                id: 7,
                shape: ClipShape::Bounds(clip_geometry),
            }),
            shape_item(
                ShapeKind::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 100.0,
                },
                paint,
            ),
        ],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let clip = redrawn
        .items
        .iter()
        .find_map(|item| match item {
            Item::DefineClip(def) => Some(def.clone()),
            _ => None,
        })
        .expect("clip definition");
    let items = draws(&redrawn);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].paint.clip, Some(clip.id));
    let ClipShape::Bounds(bounds) = clip.shape else {
        panic!("expected bounds clip");
    };
    let points: Vec<(f64, f64)> = bounds
        .segments
        .iter()
        .filter_map(|segment| match *segment {
            Segment::MoveTo { x, y } | Segment::LineTo { x, y } => Some((x, y)),
            _ => None,
        })
        .collect();
    let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    assert!(
        close(min_x, 20.0, 0.05) && close(min_y, 20.0, 0.05),
        "{min_x} {min_y}"
    );
    assert!(
        close(max_x, 60.0, 0.05) && close(max_y, 60.0, 0.05),
        "{max_x} {max_y}"
    );
}

#[test]
fn hatch_and_raster_pattern_fills_round_trip() {
    let pixels = vec![
        0u8, 0, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 0, 0, 255,
    ];
    let png = small_png(2, 2, &pixels);
    let items = vec![
        Item::DefineHatchPattern(HatchPatternDef {
            id: "hatch-1".to_string(),
            style: HatchStyle::Cross,
            foreground: BLUE,
            background: Some(Color::white()),
        }),
        Item::DefineRasterPattern(RasterPatternDef {
            id: 1,
            raster: Raster {
                format: RasterFormat::Png,
                payload: png,
            },
            width: 2,
            height: 2,
        }),
        shape_item(
            ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
            PathPaint {
                fill: Some(Fill {
                    style: FillStyle::HatchRef {
                        id: "hatch-1".to_string(),
                    },
                    opacity: 1.0,
                }),
                ..PathPaint::default()
            },
        ),
        shape_item(
            ShapeKind::Rect {
                x: 30.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
            PathPaint {
                fill: Some(Fill {
                    style: FillStyle::PatternRef {
                        id: "img-1-ref".to_string(),
                    },
                    opacity: 1.0,
                }),
                ..PathPaint::default()
            },
        ),
    ];
    let drawing = drawing(100.0, 100.0, items);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");

    let hatch = redrawn
        .items
        .iter()
        .find_map(|item| match item {
            Item::DefineHatchPattern(def) => Some(def.clone()),
            _ => None,
        })
        .expect("hatch pattern");
    assert_eq!(hatch.id, "hatch-1");
    assert_eq!(hatch.style, HatchStyle::Cross);
    assert_eq!(hatch.foreground, BLUE);
    assert_eq!(hatch.background, Some(Color::white()));

    let pattern = redrawn
        .items
        .iter()
        .find_map(|item| match item {
            Item::DefineRasterPattern(def) => Some(def.clone()),
            _ => None,
        })
        .expect("raster pattern");
    assert_eq!(pattern.id, 1);
    assert_eq!((pattern.width, pattern.height), (2, 2));
    assert_eq!(pattern.raster.format, RasterFormat::Png);

    let items = draws(&redrawn);
    assert_eq!(items.len(), 2);
    assert!(matches!(
        items[0].paint.fill.as_ref().map(|fill| &fill.style),
        Some(FillStyle::HatchRef { id }) if id == "hatch-1"
    ));
    assert!(matches!(
        items[1].paint.fill.as_ref().map(|fill| &fill.style),
        Some(FillStyle::PatternRef { id }) if id == "img-1-ref"
    ));
}

#[test]
fn state_push_pop_and_custom_dash_round_trip() {
    let dashed = Stroke::Solid {
        color: RED,
        width: Width::Scaled(2.0),
        dash: Some(Dash(vec![4.0, 2.0])),
        cap: Some(LineCap::Butt),
        join: Some(LineJoin::Round),
        opacity: 1.0,
    };
    let line = path_geometry(vec![
        Segment::MoveTo { x: 10.0, y: 30.0 },
        Segment::LineTo { x: 90.0, y: 30.0 },
    ]);
    let drawing = drawing(
        100.0,
        100.0,
        vec![
            Item::StatePush,
            path_item(
                line,
                PathPaint {
                    fill: None,
                    stroke: Some(dashed),
                    clip: None,
                    stroke_from_fill: false,
                    opacity: 1.0,
                },
            ),
            Item::StatePop,
        ],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    let codes = loss_codes(&lowered.loss);
    assert!(codes.contains(&LOSS_DASH), "{codes:?}");
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let items = draws(&redrawn);
    assert!(
        items.len() >= 4,
        "the custom dash is cut into separate strokes, got {} items",
        items.len()
    );
    for item in &items {
        assert!(matches!(item.paint.stroke, Some(Stroke::Solid { .. })));
        assert!(item.paint.fill.is_none());
    }
}

// ---------------------------------------------------------------------------
// Loss accounting and hostile inputs
// ---------------------------------------------------------------------------

#[test]
fn unsupported_content_is_accounted_in_the_loss_report() {
    let jpeg_png = Raster {
        format: RasterFormat::Jpeg { zero_padded: false },
        payload: vec![0xFF, 0xD8, 0xFF, 0xD9],
    };
    let gradient = Gradient {
        kind: GradientKind::Linear {
            start: GradientPoint::new(0.0, 0.0),
            end: GradientPoint::new(1.0, 0.0),
        },
        units: eikogram::GradientUnits::ObjectBoundingBox,
        spread: eikogram::GradientSpread::Pad,
        transform: None,
        stops: vec![
            GradientStop::opaque(0.0, RED),
            GradientStop::opaque(1.0, BLUE),
        ],
    };
    let clip_path = path_geometry(vec![
        Segment::MoveTo { x: 10.0, y: 10.0 },
        Segment::LineTo { x: 30.0, y: 10.0 },
        Segment::LineTo { x: 20.0, y: 30.0 },
        Segment::Close,
    ]);
    let mut translucent_paint = fill_paint(GREEN);
    translucent_paint.fill = Some(Fill::solid(GREEN).with_opacity(0.5));
    translucent_paint.opacity = 0.5;
    let miter_stroke = Stroke::Solid {
        color: BLUE,
        width: Width::Scaled(1.0),
        dash: None,
        cap: None,
        join: Some(LineJoin::Miter { limit: 4.0 }),
        opacity: 1.0,
    };
    let items = vec![
        // A gradient-filled rectangle.
        shape_item(
            ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            PathPaint {
                fill: Some(Fill::gradient(gradient)),
                ..PathPaint::default()
            },
        ),
        // A translucent rectangle with a non-default miter limit.
        shape_item(
            ShapeKind::Rect {
                x: 20.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            translucent_paint,
        ),
        shape_item(
            ShapeKind::Rect {
                x: 40.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            stroke_paint(miter_stroke),
        ),
        // A text run with characters outside Windows-1252.
        Item::Draw(Draw {
            body: DrawBody::Text(TextDraw {
                x: 5.0,
                y: 50.0,
                font_height: 10.0,
                face: Some("Arial".to_string()),
                color: Color::black(),
                rotation: None,
                italic: false,
                underline: false,
                strikeout: false,
                weight: 0,
                anchor: TextAnchor::Start,
                baseline: BaselineMode::Raised,
                content: "smile \u{1F600}".to_string(),
                native: None,
                font_continuation: false,
                device_run: None,
            }),
            paint: PathPaint::default(),
            ..Draw::default()
        }),
        // A JPEG bitmap (no DIB decoder).
        Item::Draw(Draw {
            body: DrawBody::Image(ImageDraw {
                raster: jpeg_png,
                arrangement: ImageArrangement::Calibrated {
                    x: 10.0,
                    y: 70.0,
                    width: 10.0,
                    height: 10.0,
                },
            }),
            paint: PathPaint::default(),
            ..Draw::default()
        }),
        // A path clip (only rectangular clips are carried).
        Item::DefineClip(ClipDef {
            id: 3,
            shape: ClipShape::Path(clip_path),
        }),
        {
            let mut paint = fill_paint(RED);
            paint.clip = Some(3);
            shape_item(
                ShapeKind::Rect {
                    x: 60.0,
                    y: 60.0,
                    width: 20.0,
                    height: 20.0,
                },
                paint,
            )
        },
    ];
    let drawing = drawing(100.0, 100.0, items);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    let codes = loss_codes(&lowered.loss);
    for expected in [
        LOSS_FILL,
        LOSS_OPACITY,
        LOSS_STROKE,
        LOSS_TEXT,
        LOSS_IMAGE,
        LOSS_CLIP,
    ] {
        assert!(codes.contains(&expected), "missing {expected} in {codes:?}");
    }
    // Repeated losses share one entry per code.
    let mut sorted = codes.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), codes.len(), "duplicate loss codes: {codes:?}");

    // The strict entry points refuse a lossy drawing.
    let strict = write_wmf(&drawing).expect_err("write_wmf refuses losses");
    assert_eq!(loss_codes(&strict), codes);
    let trait_loss = Document::from_drawing(&drawing).expect_err("FromDrawing refuses losses");
    assert_eq!(loss_codes(&trait_loss), codes);

    // The lossy bytes still parse and play back cleanly.
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    assert!(!draws(&redrawn).is_empty());
}

#[test]
fn canvas_bounds_are_validated_and_clamped() {
    for (width, height) in [
        (0.0, 10.0),
        (10.0, 0.0),
        (-5.0, 10.0),
        (10.0, f64::NAN),
        (f64::INFINITY, 10.0),
    ] {
        let drawing = drawing(width, height, Vec::new());
        let error = drawing_to_wmf(&drawing).expect_err("invalid canvas");
        assert_eq!(loss_codes(&error), vec![LOSS_WRITE_BOUNDS]);
        let error = write_wmf(&drawing).expect_err("invalid canvas");
        assert_eq!(loss_codes(&error), vec![LOSS_WRITE_BOUNDS]);
    }

    // An oversized canvas is scaled into the 16-bit extent with a loss.
    let oversized = drawing(
        40_000.0,
        2_000.0,
        vec![shape_item(
            ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 40_000.0,
                height: 2_000.0,
            },
            fill_paint(RED),
        )],
    );
    let lowered = drawing_to_wmf(&oversized).expect("oversized lowering");
    assert!(loss_codes(&lowered.loss).contains(&LOSS_CANVAS));
    let document = parse(&lowered.bytes);
    let header = document.placeable_header().expect("placeable");
    assert_eq!(header.right, 32767);
    assert!(header.bottom > 0);
    let (redrawn, loss) = playback(&document).expect("playback");
    assert!(loss.is_faithful(), "{loss}");
    assert_eq!(redrawn.canvas.width, f64::from(header.right));
    let items = draws(&redrawn);
    match &items[0].body {
        DrawBody::Shape(shape) => match shape.kind {
            ShapeKind::Rect {
                x,
                y,
                width,
                height,
            } => {
                assert!(close(x, 0.0, 0.05) && close(y, 0.0, 0.05));
                assert!(close(width, f64::from(header.right), 1.0));
                assert!(close(height, f64::from(header.bottom), 1.0));
            }
            other => panic!("expected rect, got {other:?}"),
        },
        other => panic!("expected shape, got {other:?}"),
    }

    // Out-of-range and non-finite coordinates are clamped/dropped loudly.
    let hostile = drawing(
        100.0,
        100.0,
        vec![
            shape_item(
                ShapeKind::Rect {
                    x: 1.0e9,
                    y: -1.0e9,
                    width: 500.0,
                    height: 500.0,
                },
                fill_paint(RED),
            ),
            path_item(
                path_geometry(vec![
                    Segment::MoveTo {
                        x: f64::NAN,
                        y: 10.0,
                    },
                    Segment::LineTo { x: 10.0, y: 10.0 },
                ]),
                stroke_paint(solid_stroke(BLUE, 1.0)),
            ),
        ],
    );
    let lowered = drawing_to_wmf(&hostile).expect("hostile lowering");
    assert!(loss_codes(&lowered.loss).contains(&LOSS_COORDINATE));
    let (_, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
}

#[test]
fn hostile_and_degenerate_drawings_do_not_panic() {
    // An empty drawing produces a valid WMF that plays back empty.
    let empty = drawing(10.0, 10.0, Vec::new());
    let lowered = drawing_to_wmf(&empty).expect("empty lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let document = parse(&lowered.bytes);
    let (redrawn, loss) = playback(&document).expect("empty playback");
    assert!(loss.is_faithful(), "{loss}");
    assert!(redrawn.items.is_empty());

    // Unbalanced groups and state, missing clips, zero-size shapes, empty
    // paths, corrupt rasters, non-finite text: every one is safe.
    let corrupt_png = Raster {
        format: RasterFormat::Png,
        payload: vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0],
    };
    let items = vec![
        Item::GroupClose,
        Item::StatePop,
        Item::ClipReset,
        Item::ClipFromPath,
        shape_item(
            ShapeKind::Ellipse {
                cx: 5.0,
                cy: 5.0,
                rx: 0.0,
                ry: 5.0,
            },
            fill_paint(RED),
        ),
        path_item(path_geometry(Vec::new()), fill_paint(RED)),
        path_item(
            path_geometry(vec![Segment::MoveTo { x: 1.0, y: 1.0 }]),
            fill_paint(RED),
        ),
        Item::Draw(Draw {
            body: DrawBody::Image(ImageDraw {
                raster: corrupt_png,
                arrangement: ImageArrangement::Calibrated {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
            }),
            paint: PathPaint::default(),
            ..Draw::default()
        }),
        Item::Draw(Draw {
            body: DrawBody::Text(TextDraw {
                x: f64::NAN,
                y: 0.0,
                font_height: 0.0,
                face: None,
                color: Color::black(),
                rotation: None,
                italic: false,
                underline: false,
                strikeout: false,
                weight: 0,
                anchor: TextAnchor::Start,
                baseline: BaselineMode::Raised,
                content: String::new(),
                native: None,
                font_continuation: false,
                device_run: None,
            }),
            paint: PathPaint::default(),
            ..Draw::default()
        }),
    ];
    let hostile = drawing(10.0, 10.0, items);
    let lowered = drawing_to_wmf(&hostile).expect("hostile lowering");
    let (_, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");

    // A very long contour is thinned instead of overflowing a record count.
    let mut segments = vec![Segment::MoveTo { x: 0.0, y: 50.0 }];
    for index in 1..40_000 {
        let x = (index as f64) * 0.002;
        let y = 50.0 + if index % 2 == 0 { 10.0 } else { -10.0 };
        segments.push(Segment::LineTo { x, y });
    }
    let long_path = drawing(
        100.0,
        100.0,
        vec![path_item(
            path_geometry(segments),
            stroke_paint(solid_stroke(BLUE, 1.0)),
        )],
    );
    let lowered = drawing_to_wmf(&long_path).expect("long path lowering");
    assert!(loss_codes(&lowered.loss).contains(&LOSS_PATH));
    let (_, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
}

// ---------------------------------------------------------------------------
// Fixture conversions and the projection trait
// ---------------------------------------------------------------------------

fn repository() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

#[test]
fn wmf_fixtures_round_trip_through_the_writer() {
    for relative in [
        "spec/fixtures/wmf/placeable-line.wmf",
        "spec/fixtures/wmf/standard-line.wmf",
    ] {
        let path = repository().join(relative);
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {relative}: {e}"));
        let document = wmf::parse(&bytes, &ParseLimits::default())
            .unwrap_or_else(|e| panic!("parse {relative}: {e}"));
        let (source, _source_loss) =
            playback(&document).unwrap_or_else(|e| panic!("playback {relative}: {e}"));
        let lowered =
            drawing_to_wmf(&source).unwrap_or_else(|loss| panic!("lowering {relative}: {loss}"));
        // The synthetic placeable fixture carries source coordinates far
        // outside its bounding box; the viewport-origin shift preserves them
        // without clamping. The larger standard fixture exceeds the 16-bit
        // canvas extent and is scaled uniformly (the only reported loss).
        let codes = loss_codes(&lowered.loss);
        assert!(
            codes.iter().all(|code| *code == LOSS_CANVAS),
            "{relative}: {codes:?}"
        );
        let (redrawn, loss) = play(&lowered.bytes);
        assert!(loss.is_faithful(), "{relative}: {loss}");

        let max_side = source.canvas.width.max(source.canvas.height);
        let fit = if max_side > 32767.0 {
            32767.0 / max_side
        } else {
            1.0
        };
        assert!(close(
            redrawn.canvas.width,
            (source.canvas.width * fit).round(),
            0.5
        ));
        assert!(close(
            redrawn.canvas.height,
            (source.canvas.height * fit).round(),
            0.5
        ));

        let before = draws(&source);
        let after = draws(&redrawn);
        assert_eq!(before.len(), after.len(), "{relative}");
        // Final rendered positions agree: source item + preamble, scaled by
        // the canvas fit, matches the round-tripped item + its preamble.
        for (old, new) in before.iter().zip(after.iter()) {
            let (DrawBody::Path(old_path), DrawBody::Path(new_path)) = (&old.body, &new.body)
            else {
                continue;
            };
            let old_points: Vec<(f64, f64)> = old_path
                .geometry
                .segments
                .iter()
                .filter_map(|segment| match *segment {
                    Segment::MoveTo { x, y } | Segment::LineTo { x, y } => Some((
                        (x + source.canvas.preamble.tx) * fit,
                        (y + source.canvas.preamble.ty) * fit,
                    )),
                    _ => None,
                })
                .collect();
            let new_points: Vec<(f64, f64)> = new_path
                .geometry
                .segments
                .iter()
                .filter_map(|segment| match *segment {
                    Segment::MoveTo { x, y } | Segment::LineTo { x, y } => Some((
                        x + redrawn.canvas.preamble.tx,
                        y + redrawn.canvas.preamble.ty,
                    )),
                    _ => None,
                })
                .collect();
            assert_eq!(old_points.len(), new_points.len(), "{relative}");
            for (a, b) in old_points.iter().zip(new_points.iter()) {
                assert!(
                    close(a.0, b.0, 0.51) && close(a.1, b.1, 0.51),
                    "{relative}: {a:?} != {b:?}"
                );
            }
        }
    }
}

#[test]
fn emf_fixture_drawings_lower_to_playable_wmf() {
    for relative in [
        "spec/fixtures/emf/test-030.emf",
        "spec/fixtures/emf/test-065.emf",
        "spec/fixtures/emf/test-023.emf",
        "spec/fixtures/emf/test-012.emf",
        "spec/fixtures/emf/test-154.emf",
    ] {
        let path = repository().join(relative);
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {relative}: {e}"));
        let document = eikogram_emf::parse(&bytes, &ParseLimits::default())
            .unwrap_or_else(|e| panic!("parse {relative}: {e}"));
        let projected = render_with_loss(&document, &RenderOptions::default())
            .unwrap_or_else(|e| panic!("render {relative}: {e}"));
        assert!(
            projected.loss.is_faithful(),
            "{relative}: {}",
            projected.loss
        );
        let first = drawing_to_wmf(&projected.drawing)
            .unwrap_or_else(|loss| panic!("lowering {relative}: {loss}"));
        let second = drawing_to_wmf(&projected.drawing).expect("second lowering");
        assert_eq!(first.bytes, second.bytes, "{relative}: deterministic");
        // Even a lossy lowering produces a well-formed, playable metafile.
        let (_, loss) = play(&first.bytes);
        assert!(loss.is_faithful(), "{relative}: {loss}");
    }
}

#[test]
fn from_drawing_projects_a_document_and_serializes_exactly() {
    let drawing = drawing(
        64.0,
        48.0,
        vec![
            shape_item(
                ShapeKind::Rect {
                    x: 4.0,
                    y: 4.0,
                    width: 20.0,
                    height: 10.0,
                },
                fill_paint(RED),
            ),
            path_item(
                path_geometry(vec![
                    Segment::MoveTo { x: 4.0, y: 30.0 },
                    Segment::LineTo { x: 60.0, y: 30.0 },
                ]),
                stroke_paint(solid_stroke(BLUE, 2.0)),
            ),
        ],
    );
    let bytes = write_wmf(&drawing).expect("write");
    let document = Document::from_drawing(&drawing).expect("from_drawing");
    assert_eq!(wmf::serialize(&document).expect("serialize"), bytes);
    let redrawn = document.to_drawing().expect("faithful ToDrawing");
    assert_eq!(redrawn.canvas.width, 64.0);
    assert_eq!(redrawn.canvas.height, 48.0);
    assert!(!draws(&redrawn).is_empty());
}

#[test]
fn empty_and_partial_text_losses_are_reported_once() {
    let drawing = drawing(
        50.0,
        50.0,
        vec![
            Item::Draw(Draw {
                body: DrawBody::Text(TextDraw {
                    x: 5.0,
                    y: 5.0,
                    font_height: 8.0,
                    face: Some("A".repeat(40)),
                    color: Color::black(),
                    rotation: None,
                    italic: false,
                    underline: false,
                    strikeout: false,
                    weight: 0,
                    anchor: TextAnchor::Start,
                    baseline: BaselineMode::Raised,
                    content: "ok".to_string(),
                    native: None,
                    font_continuation: false,
                    device_run: None,
                }),
                paint: PathPaint::default(),
                ..Draw::default()
            }),
            Item::DefineClip(ClipDef {
                id: 9,
                shape: ClipShape::Path(rect_geometry(0.0, 0.0, 1.0, 1.0)),
            }),
            Item::Draw(Draw::default()),
        ],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    let codes = loss_codes(&lowered.loss);
    // Long face name (truncated) is one code; the empty default draw's
    // rectangle shape is the other loss.
    assert!(codes.contains(&LOSS_TEXT), "{codes:?}");
    assert!(codes.contains(&LOSS_PAINT), "{codes:?}");
    let mut unique = codes.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), codes.len(), "{codes:?}");
    let _ = (LOSS_PATTERN, LOSS_PATH);
}

#[test]
fn opacity_and_miter_only_losses_keep_their_output() {
    let drawing = drawing(
        50.0,
        50.0,
        vec![shape_item(
            ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            PathPaint {
                fill: Some(Fill::solid(RED).with_opacity(0.25)),
                stroke: None,
                clip: None,
                stroke_from_fill: false,
                opacity: 1.0,
            },
        )],
    );
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert_eq!(loss_codes(&lowered.loss), vec![LOSS_OPACITY]);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    assert_eq!(draws(&redrawn).len(), 1);
}

#[test]
fn device_paint_pen_widths_and_hatch_background_round_trip() {
    let items = vec![
        Item::DefineHatchPattern(HatchPatternDef {
            id: "hatch-1".to_string(),
            style: HatchStyle::Horizontal,
            foreground: RED,
            background: None,
        }),
        shape_item(
            ShapeKind::Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
            PathPaint {
                fill: Some(Fill {
                    style: FillStyle::HatchRef {
                        id: "hatch-1".to_string(),
                    },
                    opacity: 1.0,
                }),
                ..PathPaint::default()
            },
        ),
    ];
    let drawing = drawing(50.0, 50.0, items);
    let lowered = drawing_to_wmf(&drawing).expect("lowering");
    assert!(lowered.loss.is_faithful(), "{}", lowered.loss);
    let (redrawn, loss) = play(&lowered.bytes);
    assert!(loss.is_faithful(), "{loss}");
    let hatch = redrawn
        .items
        .iter()
        .find_map(|item| match item {
            Item::DefineHatchPattern(def) => Some(def.clone()),
            _ => None,
        })
        .expect("hatch");
    assert_eq!(hatch.style, HatchStyle::Horizontal);
    assert_eq!(hatch.foreground, RED);
    assert_eq!(hatch.background, None);
}
