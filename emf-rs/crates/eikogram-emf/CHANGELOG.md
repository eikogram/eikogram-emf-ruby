# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Other

- Fix stable/MSRV lints and update the fuzz workspace lockfile
- Release eikogram-emf 0.1.2

### Added

- WMF writer: Eikogram Drawing lowering to placeable WMF (`eikogram::wmf::drawing_to_wmf`, `eikogram::wmf::write_wmf`, `FromDrawing for wmf::Document`), the reverse of `eikogram::wmf::playback`, with stable `wmf-lower-*` loss accounting (eikogram/eikogram-emf-ruby#212)

### Fixed

- Use libz uLong for inflate sizes (Windows GNU build)

### Other

- Eikogram ToDrawing/FromDrawing impl — the EMF projections move into the format model (eikogram/eikogram-emf-ruby#123)
- eikogram-emf / eikopixel-png / eikopixel-dib + eikopixel super-model (eikogram/eikogram-emf-ruby#123)
