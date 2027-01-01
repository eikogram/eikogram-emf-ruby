# WMF coverage and remaining acceptance

Status: partial format coverage. Typed record transport does not establish typed
coverage of every nested bitmap or Escape payload. Issue 15 and plan 09 remain
open until the residuals below have implementation and acceptance evidence.

This inventory describes the implementation at `704d77a`, with subsequent native
bridge acceptance examples. The normative local reference is [MS-WMF structures](../../reference-docs/ms-wmf/ch02-structures.md).
The scope is standard and Aldus placeable WMF, independently of EMF/EMF+.

## Headers, framing and edits

| Contract | Implementation | Evidence |
| --- | --- | --- |
| Standard types 1/2 and versions 0x0100/0x0300 | Ruby `lib/eikogram/emf/wmf/parser.rb`; Rust `emf-rs/crates/eikogram-emf/src/wmf.rs` | `spec/eikogram/emf/wmf/parser_spec.rb`; Rust `tests/wmf.rs` |
| Placeable signed bounds, checksum, reserved word, type-dependent handle | Same parsers; Ruby `lib/eikogram/emf/wmf/serializer.rb` | Parser specs include in-memory handle preservation and checksum regeneration; Rust `tests/wmf.rs` |
| Word lengths, bounded record progress, one final EOF and opaque trailing bytes | Ruby parser/serializer; Rust WMF core | Same parser specs and Rust WMF framing tests |
| Unknown function payloads and original function high bytes | Ruby `UnknownRecord` and typed `type_id`; Rust original record spans | Ruby parser and native WMF specs, including unknown zero-low-byte functions |
| Edited file size, largest-record length, placeable checksum | Ruby serializer; Rust WMF serializer | Ruby parser specs and Rust WMF edit tests |
| Object table capacity, create/select/delete validation | Ruby `lib/eikogram/emf/wmf/binary.rb`; Rust `wmf/objects.rs` | `spec/eikogram/emf/wmf/object_records_spec.rb`; Rust `tests/wmf_objects.rs`; native WMF rejection specs |
| Resource bounds | Ruby input-byte/record-count limits; Rust shared parse/serialize budgets | Ruby parser limit specs and `spec/eikogram/emf/native_wmf_limits_spec.rb`; Rust `tests/wmf.rs` budget tests |

The Rust core can retain a malformed recognized record with diagnostics. The Ruby
public parser and native hydrator enforce the Ruby compatibility contract and may
reject it. These behaviors must be described separately from byte preservation.

## Record dispatch

All 70 values in the reference's `RecordType` enumeration, including EOF, have
Ruby and Rust dispatch at this baseline. This is a dispatch inventory, not a
claim that every payload variant or playback behavior has acceptance coverage.

| Family | Ruby implementation | Rust implementation and focused tests |
| --- | --- | --- |
| Geometry, point arrays, clipping, arcs, scaling, pixel/flood operations and PatBlt | `binary.rb`, `geometry_codec.rb` | `wmf/geometry.rs`; `tests/wmf_geometry.rs` |
| State, DC stack, object selection/creation/deletion and palettes | `binary.rb`, `palette_codec.rb`, `dc_escape_codec.rb` | `wmf/state.rs`, `wmf/objects.rs`; `tests/wmf_state.rs`, `tests/wmf_objects.rs`, `tests/palette.rs` |
| TextOut and ExtTextOut | `binary.rb`, `text_codec.rb` | `wmf/text.rs`; `tests/wmf_text.rs` |
| Region creation and drawing | `region_codec.rb` | `wmf/region.rs`; `tests/wmf_region.rs` |
| Six bitmap transfer functions | `bitmap_codec.rb` | `wmf/bitmap.rs`; `tests/wmf_bitmap.rs` |
| Pattern and DIB pattern brushes | `brush_codec.rb` | `wmf/brush.rs`; `tests/wmf_brush.rs` |
| Escape and EOF | `dc_escape_codec.rb`, `parser.rb` | `wmf/escape.rs`, `wmf.rs`; `tests/wmf_escape.rs`, `tests/wmf.rs` |

Ruby codec paths above are relative to `lib/eikogram/emf/wmf/`; Rust paths are relative
to `emf-rs/crates/eikogram-emf/src/` or its sibling `tests/` directory.

## Eikogram playback

`emf-rs/crates/eikogram-emf/src/eikogram/wmf.rs` projects a parsed
`wmf::Document` into the Eikogram Drawing Model (`eikogram::Drawing`) with a
`LossReport` (step 1 of claricle/claricle#191):

- `eikogram::wmf::playback(&wmf::Document) -> Result<(Drawing, LossReport), PlaybackFailure>`
- `impl eikogram::ToDrawing for wmf::Document` (answers `Err(loss)` whenever
  the report is not faithful, matching the EMF projection)
- `PlaybackFailure::Decode` for truncated framing or a missing/invalid EOF;
  `PlaybackFailure::Dimension` for degenerate placeable bounds or a
  standard-only metafile with no drawn content.

### Playback semantics

- **Canvas and preamble** — a placeable metafile uses its bounding box
  (`right - left`, `bottom - top`) with the corner as preamble anchor; a
  standard-only metafile uses the drawn items' bounding box (at least 1 x 1)
  and the preamble shifts it to the origin.
- **Coordinates** — the GDI logical-to-device transform applies mapping mode,
  window/viewport origins and extents. `MM_TEXT` is the identity scale;
  `MM_ANISOTROPIC` uses each axis ratio; `MM_ISOTROPIC` uses the smaller axis
  scale magnitude on both axes; metric modes (`MM_LOMETRIC`, `MM_HIMETRIC`,
  `MM_LOENGLISH`, `MM_HIENGLISH`, `MM_TWIPS`) scale through the placeable
  header's `inch` (device units per inch; 96 when absent or zero) with
  positive-y-up orientation. Extents default to 1:1 and zero extents fall back
  to 1:1. `SetWindowOrg`/`SetViewportOrg`, their `Offset*` records and
  `ScaleWindowExt`/`ScaleViewportExt` update the transform.
- **State** — `SaveDC` snapshots the full device context (including mapping
  state, selections, palette and clip). `RestoreDC` addresses saved levels with
  GDI's negative-relative/positive-absolute rule; levels are non-popping, like
  the crate's EMF device-context stack.
- **Objects** — creation records occupy the slot the parser assigned
  (`Record::object_index`); `SelectObject`/`DeleteObject` address those slots,
  and stock objects are selected through `0x8000..0x8008`
  (white/ltgray/gray/dkgray/black/null brush, white/black/null pen). Defaults:
  solid black one-unit pen, solid white brush, 12-unit default font, black
  text on white, opaque background mode, `MM_TEXT`.
- **Paint** — closed shapes resolve the brush as fill and the pen as stroke
  (solid, dash/dot patterns, cap/join style bits); open paths stroke only;
  null pens emit no stroke and hollow brushes emit `FillStyle::None`. Hatched
  brushes define a `HatchPatternDef` (`hatch-N`) and fill through it; pattern
  and DIB-pattern brushes decode their bitmap to a PNG and define a
  `RasterPatternDef` (`img-N-ref`).
- **Raster** — `BitBlt`, `StretchBlt`, `DIBBitBlt`, `DIBStretchBlt`,
  `SetDibToDev` and `StretchDib` lower the source to a calibrated `ImageDraw`
  at the mapped destination. `BitBlt`/`StretchBlt` sources are `Bitmap16`
  (1/4/8/16/24/32 bpp); DIB sources cover `BITMAPCOREHEADER` and
  `BITMAPINFOHEADER` BI_RGB/BI_BITFIELDS/BI_JPEG/BI_PNG, with
  `DIB_PAL_COLORS`/`DIB_PAL_INDICES` resolved through the selected palette.
  `PatBlt` fills with the current brush for `PATCOPY` and a solid colour for
  `BLACKNESS`/`WHITENESS`; `SetPixel` lowers to a one-unit filled square.
- **Text** — `TextOut` and `ExtTextOut` emit a `TextDraw` with the mapped
  position, resolved font height, face, weight, italic/underline/strikeout,
  escapement rotation, text colour and alignment anchor/baseline.
  `ETO_OPAQUE` emits the background rectangle; `ETO_CLIPPED` defines a clip
  for the text run alone.
- **Clipping and regions** — `IntersectClipRect` intersects the current clip
  and defines a new `ClipDef` using the crate's BSD-rand id stream;
  `OffsetClipRgn` shifts it. Region objects retain their scan spans:
  `SelectClipRegion` defines the region path as the clip, `FillRegion` and
  `PaintRegion` fill the region path (with the referenced/current brush), and
  `FrameRegion` strokes the region outline with a solid brush at the larger of
  the two mapped frame extents.

### Loss codes

Every unrepresentable record or state change is recorded in the `LossReport`
with a stable code (constants exported from `eikogram::wmf`):

| Code | Trigger |
| --- | --- |
| `wmf-record-malformed` | a recognized record whose typed payload failed to decode was skipped |
| `wmf-record-unsupported` | an unknown or unplayed record function was skipped |
| `wmf-escape-unsupported` | a `META_ESCAPE` printer escape was not played |
| `wmf-version-unsupported` | the header version is neither `0x0100` nor `0x0300` |
| `wmf-dib-version-unsupported` | a DIB-bearing record in version `0x0100` |
| `wmf-placeable-checksum-mismatch` | the placeable checksum did not match |
| `wmf-map-mode-unsupported` | `SetMapMode` carried an unknown mode; played as `MM_TEXT` |
| `wmf-scale-extent-invalid` | `ScaleWindowExt`/`ScaleViewportExt` zero denominator |
| `wmf-object-invalid` | a record referenced a missing or wrong-kind object |
| `wmf-object-table-full` | an object creator had no free slot |
| `wmf-stock-object-unknown` | `SelectObject` named an unknown stock object |
| `wmf-restore-dc-invalid` | `RestoreDC` addressed a level that does not exist |
| `wmf-clip-exclude-unsupported` | `ExcludeClipRect` is not representable; clip unchanged |
| `wmf-region-invert-unsupported` | `InvertRegion` requires pixel inversion |
| `wmf-region-frame-unsupported` | `FrameRegion` with a non-solid or hollow brush |
| `wmf-flood-fill-unsupported` | `FloodFill`/`ExtFloodFill` need a source surface |
| `wmf-raster-op-unsupported` | a raster operation other than `SRCCOPY`/`PATCOPY`/`BLACKNESS`/`WHITENESS` |
| `wmf-bitmap-source-absent` | a bitmap transfer without an embedded source bitmap |
| `wmf-bitmap-crop-unsupported` | a source rectangle offset from or smaller than the bitmap |
| `wmf-dib-unsupported` | an undecodable bitmap or DIB payload |
| `wmf-palette-missing` | palette-indexed pixels without a usable selected palette |
| `wmf-palette-not-selected` | a palette mutation record with no selected palette |
| `wmf-poly-invalid` | polygon counts disagree with the point array |
| `wmf-text-glyph-index` | `ExtTextOut` with `ETO_GLYPH_INDEX` is not played as text |
| `wmf-text-charset-unsupported` | non-ANSI text bytes were decoded as Windows-1252 |
| `wmf-text-spacing-ignored` | `Dx`, character extra or justification spacing is ignored |
| `wmf-text-options-unsupported` | other option bits or `TA_UPDATECP` are not represented |
| `wmf-pen-style-unsupported` | a pen style outside `PS_SOLID`..`PS_INSIDEFRAME` |
| `wmf-brush-style-unsupported` | a `CreateBrushIndirect` style not solid/null/hatched |
| `wmf-rop2-unsupported` | `SetRop2` with a mix mode other than `R2_COPYPEN` |
| `wmf-poly-fill-mode-unsupported` | `SetPolyFillMode` other than alternate |
| `wmf-layout-unsupported` | `SetLayout` other than left-to-right |

### Writer (Drawing -> placeable WMF)

`emf-rs/crates/eikogram-emf/src/eikogram/wmf_write.rs` implements the reverse
projection (step 5 of claricle/claricle#191, eikogram/eikogram-emf-ruby#212):

- `eikogram::wmf::drawing_to_wmf(&Drawing) -> Result<LoweredWmf, LossReport>`
  returns the placeable WMF bytes plus the loss report of everything WMF
  cannot express faithfully;
- `eikogram::wmf::write_wmf(&Drawing) -> Result<Vec<u8>, LossReport>` refuses
  any loss (the faithful trait contract);
- `impl eikogram::FromDrawing for wmf::Document` parses the written bytes
  through the checked WMF parser.

The writer emits the placeable header (canvas bounds, 96-dpi-scaled logical
units an inch, checksum), the memory metafile header, and a record stream the
existing playback accepts without loss: `MM_ANISOTROPIC` window/viewport
mapping with a viewport-origin shift centring the content extent in the
16-bit range, `Rectangle`/`RoundRect`/`Ellipse`/`Arc`/`Chord`/`Pie`,
`Polygon`/`PolyPolygon`/`Polyline` (curves flattened, custom dashes cut),
solid/hatched/DIB-pattern brushes, pens, `CreateFontIndirect` + `TextOut`,
`StretchDib` bitmaps, and `SaveDC`/`IntersectClipRect`/`RestoreDC` clip
scopes. A run's normalized `PathPaint` is used when it carries paint; a
carried `device_paint` (the reverse lane's resolved pen and brush) is used
otherwise, so SVG-ingested drawings lower faithfully.

Loss codes are stable `wmf-lower-*` constants re-exported from
`eikogram::wmf` (`LOSS_CANVAS`, `LOSS_COORDINATE`, `LOSS_TRANSFORM`,
`LOSS_CLIP`, `LOSS_STATE`, `LOSS_PAINT`, `LOSS_FILL`, `LOSS_PATTERN`,
`LOSS_OPACITY`, `LOSS_STROKE`, `LOSS_DASH`, `LOSS_TEXT`, `LOSS_IMAGE`,
`LOSS_PATH`, `LOSS_OBJECTS`); an invalid canvas answers the
`wmf-write-bounds` error. Each code is recorded once per lowering.

The record layouts follow MS-WMF (clean-room); the writer design adapts
Photocraft's `craft-metafile` WMF writer (`write::wmf`, MIT OR Apache-2.0):
placeable checksum, lowest-free-slot object allocation, curve flattening into
polygons/polylines, and the loss accounting style. No new dependencies were
added; PNG payloads decode through the crate's existing raster helpers.

### Evidence and remaining gaps

`emf-rs/crates/eikogram-emf/tests/wmf_playback.rs` builds real WMF bytes and
covers shapes, window/viewport mapping and all mapping modes, pen/brush/stock
selection, state save/restore, text runs (opaque/clipped), clipping and region
records, bitmap lowering, loss entries, determinism and failure modes. Unit
tests in `src/eikogram/wmf.rs` cover the DIB and Bitmap16 pixel decoders
against real packed byte layouts. `tests/wmf_write.rs` covers the writer:
placeable/bounds/payload validation, shapes/paths/curves/arcs, text and
bitmaps, device-paint and canvas-scale lowering, clipping, patterns, dashes,
loss accounting, hostile inputs and WMF/EMF fixture conversions.

Remaining gaps: the hub wiring and the Ruby handler are follow-ups
(claricle-rs `Format::Wmf` target is claricle/claricle-rs#29). On the
playback side `META_ESCAPE` (including path escapes), `ExcludeClipRect`,
flood fill, region inversion, non-copy raster operations, source-rectangle
cropping, text justification and character spacing, non-Windows-1252
codepages, vertical text and bitmap rotation are not played and report
losses. The writer does not encode JPEG payloads (no DIB decoder in this
crate) and reports them. No rendering golden or licensed real-world WMF
playback corpus is claimed yet.

## Nested payloads and native transport

| Payload | Current semantic coverage | Remaining boundary |
| --- | --- | --- |
| Bitmap16 and DIB transfer sources | Rust exposes optional typed views and compatible replacement. Ruby exposes read-only `typed_image` on the six transfer records (`Eikogram::Emf::Wmf::Dib`, `Bitmap16`, `BitmapImage::ABSENT`) over the retained bytes | Ruby has no replacement API. Compressed pixel data remains opaque. |
| Pattern brushes | Rust validates pattern sizing and exposes DIB target views; Ruby validates pattern sizing and exposes `DibCreatePatternBrush#target_dib` and `#effective_color_usage` | Ruby has no target replacement API. |
| Region scans and fonts | Both implementations expose typed scans and fixed font fields | No missing typed interior identified in this inventory. |
| Recognized Escape subtypes | Rust exposes fixed, counted and SPCLPASSTHROUGH2 views. Ruby exposes `Escape#typed_payload`, `#typed_counted_payload` and `#typed_special_passthrough2_payload` over the retained bytes | Ruby has no replacement API. GETCOLORTABLE and EPS views remain Rust-only. Bytes remain inert. |
| Embedded EMF Escape (0x000F) | Both sides validate the 34-byte metadata, the 8,192-byte segment limit, record count, remaining/total arithmetic and completion, and assemble consecutive segments into EMF bytes: Rust `EscapeRecord::embedded_emf_segment`, `assemble_embedded_emf`, `Document::embedded_emf_sequences`; Ruby `Eikogram::Emf::Wmf::EmbeddedEmf.segment`, `.assemble`, `.sequences` | Assembly never parses the EMF; the caller passes the bytes to the EMF parser. A checksum mismatch is reported (`checksum_valid`), not rejected. ByteCount is checked as 34 plus CurrentRecordSize: the reference text says 34 plus EnhancedMetafileDataSize, which cannot hold across 8,192-byte segments. Behavior on real Windows-written streams is unverified. |

The native snapshot's families 0–13 carry opaque records, EOF and all typed record
groups above. Full function words, source spans and bitmap presence are retained.
The ABI is documented in
[wmf-snapshot-v1.md](../../emf-rs/crates/eikogram-emf-ffi/wmf-snapshot-v1.md).
Ruby hydration validates snapshot fields against source bytes. Existing bridge
tests cover unknown siblings, typed high function bytes, trailing bytes, DC state
and Escape padding/suffix. Direct hydrator tests additionally cover optional
bitmap forms and invalid source/family combinations.

`spec/eikogram/emf/native_wmf_spec.rb` covers public bridge parity for BitBlt with and
without a source bitmap. `spec/eikogram/emf/native_wmf_optional_bitmap_spec.rb` extends
that comparison to StretchBlt, DibBitBlt and DibStretchBlt, including reserved
words, absent-source suffixes and signed coordinates. These examples compare
typed fields and exact serialization against the Ruby fallback, with Ruby parsing
prohibited during the native phase.

`spec/eikogram/emf/native_wmf_bitmap_controls_spec.rb` checks native rejection of malformed
bitmap records and valid bitmap edits across all six transfer functions without
Ruby retry. `spec/eikogram/emf/native_wmf_unknown_identity_spec.rb` checks preservation of
unknown function words above 0x7FFF through known-sibling edits in both containers.
These generated bridge examples establish transport behavior; nested bitmap
semantics and independent corpus acceptance remain separate requirements.

Rust's advisory `DibUnsupportedByVersion` diagnostic for version 0x0100 is not
surfaced in Ruby's model. Both the fallback and native Ruby paths accept and
preserve that record, as checked by `spec/eikogram/emf/native_wmf_version_spec.rb` for
both supported header versions.

## Fixtures and independent evidence

The checked-in WMF corpus contains two synthetic line documents:
`spec/fixtures/wmf/standard-line.wmf` and `placeable-line.wmf`. They cover both
containers, signed coordinates and an unknown sibling; generated examples in
`spec/eikogram/emf/wmf/` cover additional record families. They are not a broad licensed
real-world WMF corpus. `spec/support/fixture_manifest.rb` discovers both files
and labels WMF provenance synthetic. The checked-in manifest at this baseline
contains no WMF rows; reconciling it belongs to the existing manifest owner.

Open acceptance evidence includes licensed real-world examples for the promised
families, rendering goldens or a documented independent semantic oracle for each
applicable family, and WMF resilience/fuzz seed coverage. Passing generated
round-trip examples alone does not close these items. No WMF rendering or fuzz
pass is claimed here.

## Follow-up order

1. Reconcile the fixture manifest through its existing owner. Optional bitmap
   bridge transport is covered by the generated parity examples above.
2. Done: embedded-EMF Escape sequence API (Rust `tests/wmf_embedded_emf.rs`, Ruby
   `spec/eikogram/emf/wmf/embedded_emf_spec.rb`).
3. Done: Ruby Bitmap16/DIB, brush-target and recognized Escape subtype views
   (`spec/eikogram/emf/wmf/dib_views_spec.rb`, `brush_escape_views_spec.rb`). The Rust views are not
   reachable through the native snapshot, so parity rests on mirrored byte vectors.
4. Supply the independent corpus, semantic/rendering and resilience evidence
   above before claiming full format acceptance.
5. Playback follow-ups: hub wiring and the Ruby handler, plus the gaps listed
   under "Eikogram playback" above. The reverse `FromDrawing`/writer for WMF
   is implemented (see "Writer (Drawing -> placeable WMF)").

Items 2–3 were additive read-only capabilities; raw bytes stay the source of truth
and unchanged documents serialize byte-identically.

## Verification boundary

The preceding typed-record checkpoint passed 200 combined Ruby/native examples
and 64 FFI tests. Those results apply to unchanged source at `704d77a`; this
inventory does not claim a new full-format suite or final-head CI pass. Native
parity checks require a library built from the matching Rust source. The combined
public bridge specs (the original plus the five focused files above) passed
17 examples with no failures; the six new Ruby files passed changed-file lint.
These checks do not replace final-head CI or independent corpus acceptance.
