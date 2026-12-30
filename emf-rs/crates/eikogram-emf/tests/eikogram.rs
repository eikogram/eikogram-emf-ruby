//! The eikogram projection contract (claricle/claricle#125): `eikogram-emf`
//! implements `eikogram::ToDrawing` / `FromDrawing` in its `eikogram` module.
//! These tests drive the traits end to end over synthetic documents and a
//! representative slice of the committed EMF fixture corpus.

use std::path::{Path, PathBuf};

use eikogram::{
    Arrangement, Canvas, Color, Draw, DrawBody, Drawing, Fill, FillStyle, FromDrawing, Gradient,
    GradientKind, GradientPoint, GradientStop, GradientUnits, Item, PathPaint, Preamble, ShapeDraw,
    ShapeKind, ToDrawing,
};
use eikogram_emf::eikogram::{
    drawing_to_emf, render, render_with_loss, LoweringFailure, RenderFailure, RenderOptions,
};
use eikogram_emf::{parse, serialize, Document, ParseLimits};

fn record(kind: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = kind.to_le_bytes().to_vec();
    bytes.extend_from_slice(&(8 + payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

/// A minimal 88-byte EMF header with the given bounds.
fn header(bounds: [i32; 4]) -> Vec<u8> {
    let mut bytes = vec![0u8; 88];
    bytes[..4].copy_from_slice(&1u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&88u32.to_le_bytes());
    for (index, value) in bounds.iter().enumerate() {
        let at = 8 + index * 4;
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[40..44].copy_from_slice(&0x464d_4520u32.to_le_bytes()); // " EMF"
    bytes[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // version
    bytes
}

fn eof() -> Vec<u8> {
    record(14, &[0, 0, 0, 0, 16, 0, 0, 0, 20, 0, 0, 0])
}

fn rectangle(bounds: [i32; 4]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(16);
    for value in bounds {
        payload.extend_from_slice(&value.to_le_bytes());
    }
    record(43, &payload)
}

fn minimal_document_bytes() -> Vec<u8> {
    let mut bytes = header([0, 0, 100, 50]);
    bytes.extend(rectangle([10, 10, 60, 40]));
    bytes.extend(eof());
    bytes
}

#[test]
fn described_headers_keep_text_out_of_the_optional_fields() {
    for (offset, size) in [(88u32, 92u32), (88, 96), (88, 108), (100, 104), (108, 112)] {
        let mut bytes = header([0, 0, 100, 50]);
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes[60..64].copy_from_slice(&((size - offset) / 2).to_le_bytes());
        bytes[64..68].copy_from_slice(&offset.to_le_bytes());
        bytes.resize(offset as usize, 0);
        bytes.extend_from_slice(&[b'A', 0]);
        bytes.resize(size as usize, 0);
        bytes.extend(rectangle([10, 10, 60, 40]));
        bytes.extend(eof());

        let doc = parse(&bytes, &ParseLimits::default()).expect("described header");
        assert_eq!(doc.header().pixel_format.is_some(), offset >= 100);
        assert_eq!(doc.header().micrometers.is_some(), offset >= 108);
        assert_eq!(doc.records()[0].offset(), size as usize);
        assert_eq!(serialize(&doc).unwrap(), bytes);
        assert!(!doc.to_drawing().unwrap().items.is_empty());
    }
}

#[test]
fn broken_framing_round_trips_but_cannot_project_a_partial_drawing() {
    let mut prefix = header([0, 0, 100, 50]);
    prefix.extend(rectangle([10, 10, 60, 40]));
    let mut zero = record(43, &[]);
    zero[4..8].fill(0);
    zero.extend(eof());
    for tail in [zero, eof()[..5].to_vec(), eof()[..12].to_vec(), vec![]] {
        let bytes = [prefix.as_slice(), &tail].concat();
        let doc = parse(&bytes, &ParseLimits::default()).expect("recover for inspection");
        assert_eq!(serialize(&doc).unwrap(), bytes);
        assert!(matches!(
            render(&doc, &RenderOptions::default()),
            Err(RenderFailure::Decode(_))
        ));
        let loss = doc.to_drawing().expect_err("partial drawing");
        assert_eq!(loss.entries()[0].code, "emf-parse");
        if !tail.is_empty() {
            assert!(loss.entries()[0].detail.contains("offset 112"));
        }
    }
}

#[test]
fn to_drawing_projects_a_document_and_matches_render() {
    let bytes = minimal_document_bytes();
    let document = parse(&bytes, &ParseLimits::default()).expect("parse");
    let drawing = document.to_drawing().expect("to_drawing");
    assert_eq!(drawing.canvas.width, 100.0);
    assert_eq!(drawing.canvas.height, 50.0);
    assert_eq!(drawing.canvas.preamble, Preamble { tx: 0.0, ty: 0.0 });
    assert!(!drawing.items.is_empty());
    let rendered =
        render(&document, &RenderOptions::default()).expect("render with default options");
    assert_eq!(drawing, rendered);
}

#[test]
fn from_drawing_projects_back_to_a_document_and_round_trips() {
    let bytes = minimal_document_bytes();
    let document = parse(&bytes, &ParseLimits::default()).expect("parse");
    let drawing = document.to_drawing().expect("to_drawing");

    let emitted = drawing_to_emf(&drawing).expect("drawing_to_emf");
    let projected = Document::from_drawing(&drawing).expect("from_drawing");
    assert_eq!(serialize(&projected).expect("serialize"), emitted);
    let reparsed = parse(&emitted, &ParseLimits::default()).expect("re-parse");
    assert_eq!(
        serialize(&reparsed).expect("re-serialize"),
        emitted,
        "the eikogram projection's EMF is unchanged under parse/serialize"
    );

    let redrawn = reparsed.to_drawing().expect("re-render");
    assert_eq!(redrawn.canvas, drawing.canvas);
}

#[test]
fn empty_drawing_lowers_through_from_drawing() {
    let drawing = Drawing::new(Canvas {
        width: 10.0,
        height: 20.0,
        preamble: Preamble { tx: 0.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 1,
    });
    let document = Document::from_drawing(&drawing).expect("empty drawing lowers");
    let bytes = serialize(&document).expect("serialize");
    let reparsed = parse(&bytes, &ParseLimits::default()).expect("parse");
    let redrawn = reparsed.to_drawing().expect("re-render");
    assert_eq!(redrawn.canvas.width, 10.0);
    assert_eq!(redrawn.canvas.height, 20.0);
    assert!(redrawn.items.is_empty());
}

#[test]
fn to_drawing_reports_a_render_failure_as_a_loss() {
    let mut bytes = header([0, 0, 0, 0]);
    bytes.extend(eof());
    let document = parse(&bytes, &ParseLimits::default()).expect("parse");
    let loss = document
        .to_drawing()
        .expect_err("zero-sized bounds cannot render");
    assert!(!loss.is_faithful());
    assert_eq!(loss.entries().len(), 1);
    assert_eq!(loss.entries()[0].code, "emf-render");
    assert!(loss.entries()[0].detail.contains("finite and positive"));
}

/// An EMR_GRADIENTFILL (record type 118) payload: bounds, nVer, nTri, ulMode,
/// the 16-bit RGBA TriVertex array, and the mesh index array.
fn gradient_fill_payload(
    bounds: [i32; 4],
    vertices: &[(i32, i32, u16, u16, u16)],
    mode: u32,
    indices: &[u32],
) -> Vec<u8> {
    let mut payload = Vec::new();
    for value in bounds {
        payload.extend_from_slice(&value.to_le_bytes());
    }
    let count = if mode == 2 {
        indices.len() / 3
    } else {
        indices.len() / 2
    };
    payload.extend_from_slice(&(vertices.len() as u32).to_le_bytes());
    payload.extend_from_slice(&(count as u32).to_le_bytes());
    payload.extend_from_slice(&mode.to_le_bytes());
    for (x, y, red, green, blue) in vertices {
        payload.extend_from_slice(&x.to_le_bytes());
        payload.extend_from_slice(&y.to_le_bytes());
        payload.extend_from_slice(&red.to_le_bytes());
        payload.extend_from_slice(&green.to_le_bytes());
        payload.extend_from_slice(&blue.to_le_bytes());
        payload.extend_from_slice(&0xFFFFu16.to_le_bytes()); // alpha: ignored by GradientFill
    }
    for index in indices {
        payload.extend_from_slice(&index.to_le_bytes());
    }
    payload
}

fn gradient_document(
    vertices: &[(i32, i32, u16, u16, u16)],
    mode: u32,
    indices: &[u32],
) -> Document {
    let mut bytes = header([0, 0, 100, 50]);
    bytes.extend(record(
        118,
        &gradient_fill_payload([10, 10, 60, 40], vertices, mode, indices),
    ));
    bytes.extend(eof());
    parse(&bytes, &ParseLimits::default()).expect("parse gradient document")
}

#[test]
fn a_horizontal_rectangle_gradient_projects_to_a_linear_gradient_fill() {
    let document = gradient_document(
        &[(10, 10, 0xFFFF, 0, 0), (60, 40, 0, 0, 0xFFFF)],
        0,
        &[0, 1],
    );
    let projected = render_with_loss(&document, &RenderOptions::default()).expect("render");
    assert!(projected.loss.is_faithful(), "{}", projected.loss);
    assert_eq!(projected.drawing.items.len(), 1);
    let Item::Draw(draw) = &projected.drawing.items[0] else {
        panic!("gradient fill is a draw");
    };
    assert_eq!(draw.arrangement, Arrangement::RegionFillFirst);
    assert_eq!(
        draw.body,
        DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::Rect {
                x: 10.0,
                y: 10.0,
                width: 50.0,
                height: 30.0,
            },
        })
    );
    assert!(draw.paint.stroke.is_none());
    let Some(Fill {
        style: FillStyle::Gradient(gradient),
        ..
    }) = &draw.paint.fill
    else {
        panic!("expected a gradient fill");
    };
    assert_eq!(gradient.units, GradientUnits::UserSpaceOnUse);
    assert_eq!(
        gradient.kind,
        GradientKind::Linear {
            start: GradientPoint::new(10.0, 10.0),
            end: GradientPoint::new(60.0, 10.0),
        }
    );
    assert_eq!(
        gradient.stops,
        vec![
            GradientStop::opaque(0.0, Color::new(255, 0, 0)),
            GradientStop::opaque(1.0, Color::new(0, 0, 255)),
        ]
    );
    assert_eq!(
        render(&document, &RenderOptions::default()).expect("render"),
        projected.drawing
    );
    assert_eq!(
        document.to_drawing().expect("faithful trait"),
        projected.drawing
    );
}

#[test]
fn a_vertical_rectangle_gradient_projects_along_the_vertical_axis() {
    let document = gradient_document(
        &[(10, 10, 0, 0xFFFF, 0), (60, 40, 0, 0, 0xFFFF)],
        1,
        &[0, 1],
    );
    let projected = render_with_loss(&document, &RenderOptions::default()).expect("render");
    assert!(projected.loss.is_faithful(), "{}", projected.loss);
    let Item::Draw(draw) = &projected.drawing.items[0] else {
        panic!("gradient fill is a draw");
    };
    let Some(Fill {
        style: FillStyle::Gradient(gradient),
        ..
    }) = &draw.paint.fill
    else {
        panic!("expected a gradient fill");
    };
    assert_eq!(
        gradient.kind,
        GradientKind::Linear {
            start: GradientPoint::new(10.0, 10.0),
            end: GradientPoint::new(10.0, 40.0),
        }
    );
}

#[test]
fn a_triangle_gradient_mesh_is_a_reported_loss() {
    let document = gradient_document(
        &[
            (10, 10, 0xFFFF, 0, 0),
            (60, 10, 0, 0xFFFF, 0),
            (35, 40, 0, 0, 0xFFFF),
        ],
        2,
        &[0, 1, 2],
    );
    let projected = render_with_loss(&document, &RenderOptions::default()).expect("render");
    assert!(!projected.loss.is_faithful());
    assert_eq!(projected.loss.entries().len(), 1);
    assert_eq!(
        projected.loss.entries()[0].code,
        "gradient-mesh-unsupported"
    );
    assert!(projected.drawing.items.is_empty());
    let loss = document
        .to_drawing()
        .expect_err("the trait refuses a lossy projection");
    assert_eq!(loss.entries()[0].code, "gradient-mesh-unsupported");
}

#[test]
fn lowering_a_gradient_fill_is_a_loud_loss() {
    let mut drawing = Drawing::new(Canvas {
        width: 100.0,
        height: 50.0,
        preamble: Preamble { tx: 0.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 1,
    });
    drawing.items.push(Item::Draw(Draw {
        body: DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::Rect {
                x: 10.0,
                y: 10.0,
                width: 50.0,
                height: 30.0,
            },
        }),
        paint: PathPaint {
            fill: Some(Fill::gradient(Gradient::linear(
                GradientPoint::new(10.0, 10.0),
                GradientPoint::new(60.0, 10.0),
                vec![
                    GradientStop::opaque(0.0, Color::new(255, 0, 0)),
                    GradientStop::opaque(1.0, Color::new(0, 0, 255)),
                ],
            ))),
            stroke: None,
            clip: None,
            stroke_from_fill: false,
            opacity: 1.0,
        },
        arrangement: Arrangement::RegionFillFirst,
        ..Draw::default()
    }));
    let failure = drawing_to_emf(&drawing).expect_err("gradient paint has no lowering");
    assert!(matches!(failure, LoweringFailure::Unsupported(_)));
    let loss = Document::from_drawing(&drawing).expect_err("the lowering is loud");
    assert_eq!(loss.entries()[0].code, "emf-lower");
    assert!(loss.entries()[0].detail.contains("gradient"));
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// A representative slice of the fixture corpus (small files covering shapes,
/// paths, text, transforms and an embedded image); the full 208-file sweep is
/// the emf88/emf90 parity gates' job.
const FIXTURES: &[&str] = &[
    "spec/fixtures/emf/test-030.emf",
    "spec/fixtures/emf/test-065.emf",
    "spec/fixtures/emf/test-152.emf",
    "spec/fixtures/emf/test-153.emf",
    "spec/fixtures/emf/test-023.emf",
    "spec/fixtures/emf/test-092.emf",
    "spec/fixtures/emf/test-124.emf",
    "spec/fixtures/emf/test-027.emf",
    "spec/fixtures/emf/test-154.emf",
    "spec/fixtures/emf/test-029.emf",
    "spec/fixtures/emf/test-166.emf",
    "spec/fixtures/emf/test-034.emf",
    "spec/fixtures/emf/test-012.emf",
    "spec/fixtures/emf-ea/EA-test-file-003.emf",
    "spec/fixtures/simple/image1.emf",
];

#[test]
fn fixture_slice_round_trips_through_the_traits() {
    for relative in FIXTURES {
        let path = repository().join(relative);
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {relative}: {e}"));
        let document = parse(&bytes, &ParseLimits::default())
            .unwrap_or_else(|e| panic!("parse {relative}: {e}"));
        let drawing = document
            .to_drawing()
            .unwrap_or_else(|loss| panic!("to_drawing {relative}: {loss}"));
        let emitted = drawing_to_emf(&drawing)
            .unwrap_or_else(|failure| panic!("drawing_to_emf {relative}: {failure}"));
        let projected = Document::from_drawing(&drawing)
            .unwrap_or_else(|loss| panic!("from_drawing {relative}: {loss}"));
        assert_eq!(
            serialize(&projected).expect("serialize"),
            emitted,
            "{relative}"
        );
        let reparsed = parse(&emitted, &ParseLimits::default())
            .unwrap_or_else(|e| panic!("parse {relative}: {e}"));
        reparsed
            .to_drawing()
            .unwrap_or_else(|loss| panic!("re-render {relative}: {loss}"));
    }
}
