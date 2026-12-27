// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! XISF metadata extraction adapter (spec 005 T006), built on the
//! `xisf-header` crate.
//!
//! # XISF Header Format
//!
//! An XISF file (PixInsight's native format) begins with a 16-byte signature
//! followed by a 4-byte little-endian XML header length, 4-byte reserved, and
//! then the XML header itself.
//!
//! The XML `<xisf>` element contains an `<Image>` element with optional
//! `<FITSKeyword>` children. Each `<FITSKeyword>` carries `name`, `value`, and
//! `comment` attributes — exactly the FITS header keyword model.
//!
//! This extractor reads only the XML header (no pixel data) and extracts the
//! same keywords as the FITS extractor via the `<FITSKeyword>` elements, plus
//! the `<Image geometry>` attribute as native image structure. Native geometry
//! stays separate from any copied `NAXIS1`/`NAXIS2` keywords.
//!
//! No heavy C dependencies — `xisf-header` is pure Rust.
#![allow(clippy::doc_markdown)]

pub mod patch;

use std::path::Path;

use metadata_core::{
    interpret_wcs_pointing, sexagesimal_dec_to_deg, sexagesimal_ra_to_deg, with_path_keywords,
    MetadataExtractError, MetadataExtractor, NativeGeometry, RawFileMetadata,
};
use xisf_header::{Error as XisfError, FromField, GeometryError, Header, ImageGeometry};

// ── XisfExtractor ─────────────────────────────────────────────────────────────

/// Adapter that reads FITS-compatible metadata from XISF files via their XML
/// header.
///
/// Supports `.xisf` extension.
pub struct XisfExtractor;

impl MetadataExtractor for XisfExtractor {
    fn extract(&self, path: &Path) -> Result<Option<RawFileMetadata>, MetadataExtractError> {
        let ext = path.extension().and_then(|e| e.to_str()).map_or_default(str::to_ascii_lowercase);

        if !self.supports_extension(&ext) {
            return Ok(None);
        }

        // Reads only the 16-byte preamble + declared XML header (capped at
        // 8 MiB internally); never touches pixel/attachment data.
        //
        // `xisf-header` 0.4.3 length-checks before every slice, so no panic is
        // known here; the guard keeps a future parser panic from reaching the
        // inbox scan, matching the FITS adapter. It depends on panics
        // unwinding: the release profile in the workspace `Cargo.toml`
        // deliberately keeps the default `panic = "unwind"`.
        let header =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Header::read_from_file(path)))
                .map_err(|_| MetadataExtractError::Parse {
                    path: path.display().to_string(),
                    msg: "the XISF header parser panicked on malformed header bytes".to_owned(),
                })?
                .map_err(|e| map_err(&e, path))?;

        Ok(Some(with_path_keywords(parse_header(&header), path)))
    }

    fn supports_extension(&self, ext: &str) -> bool {
        ext == "xisf"
    }
}

/// The most leading bytes of a file [`XisfExtractor`] reads as its header:
/// the 16-byte preamble and the largest XML header `xisf-header` accepts.
pub const HEADER_PREFIX_MAX: usize = 16 + 8 * 1024 * 1024;

impl XisfExtractor {
    /// [`MetadataExtractor::extract`] over `bytes` already read from the start
    /// of the file at `path`, so a caller that hashed those bytes reads the
    /// header of exactly them. `path` names the file in errors only.
    ///
    /// # Errors
    /// As [`MetadataExtractor::extract`]; a prefix shorter than the header
    /// it declares is an I/O error.
    pub fn extract_from_prefix(
        &self,
        path: &Path,
        bytes: &[u8],
    ) -> Result<Option<RawFileMetadata>, MetadataExtractError> {
        let header =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Header::parse(bytes)))
                .map_err(|_| MetadataExtractError::Parse {
                    path: path.display().to_string(),
                    msg: "the XISF header parser panicked on malformed header bytes".to_owned(),
                })?
                .map_err(|e| map_err(&e, path))?;
        Ok(Some(with_path_keywords(parse_header(&header), path)))
    }
}

/// Map an `xisf_header::Error` onto this crate's error contract: signature,
/// size, encoding, and I/O failures are `Io`; XML/attribute syntax errors are
/// `Parse`.
fn map_err(e: &XisfError, path: &Path) -> MetadataExtractError {
    let msg = e.to_string();
    let path = path.display().to_string();
    match e {
        XisfError::Xml(_) | XisfError::Attr(_) => MetadataExtractError::Parse { path, msg },
        _ => MetadataExtractError::Io { path, msg },
    }
}

// ── Header field extraction ──────────────────────────────────────────────────

/// Typed keyword read that never hard-errors: a duplicated keyword
/// (`XisfError::Ambiguous`) falls back to its first occurrence instead of
/// surfacing an error, preserving this extractor's "always `None`, never
/// `Err`" field-level contract.
fn get<T: FromField>(header: &Header, key: &str) -> Option<T> {
    match header.get::<T>(key) {
        Ok(v) => v,
        Err(XisfError::Ambiguous { .. }) => header.get_all::<T>(key).into_iter().next(),
        Err(_) => None,
    }
}

/// Like [`get`] but for raw keyword text (`Header::get_str`).
fn get_str(header: &Header, key: &str) -> Option<String> {
    match header.get_str(key) {
        Ok(v) => v.map(str::to_owned),
        Err(XisfError::Ambiguous { .. }) => header.get_all::<String>(key).into_iter().next(),
        Err(_) => None,
    }
}

/// Keywords that carry the filter name, in reading order: `FILTER` first, then
/// the aliases other writers use (same set as the FITS extractor).
const FILTER_KEYWORDS: [&str; 5] = ["FILTER", "INSFLNAM", "FILT-1", "FILTNAM", "FILTNAME"];

/// Trim and treat an empty value as absent. `xisf_header`'s `FromField<String>`
/// never returns `None` for an empty-but-present keyword, unlike the numeric
/// `FromField` impls (which already reject empty text); string-typed fields
/// need this explicit check to match the FITS extractor's contract.
fn non_empty(s: Option<String>) -> Option<String> {
    s.and_then(|s| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_owned())
    })
}

/// Map the parsed `<Image geometry>` onto the shared two-dimensional contract.
///
/// Only an image with exactly two axes is `Planar`. Other dimensionalities and
/// headers with several `<Image>` elements are `Unsupported`; a missing or
/// invalid attribute is `Malformed`. Neither is projected to 2-D, and both stop
/// callers from falling back to copied `NAXIS` keywords.
fn native_geometry(parsed: Result<&ImageGeometry, GeometryError>) -> NativeGeometry {
    match parsed {
        Ok(geometry) => match geometry.dimensions() {
            &[width, height] => {
                NativeGeometry::Planar { width, height, channels: geometry.channels() }
            }
            _ => NativeGeometry::Unsupported,
        },
        Err(GeometryError::MultipleImages) => NativeGeometry::Unsupported,
        // `Missing`, `Malformed` and any future reason: unknown structure.
        Err(_) => NativeGeometry::Malformed,
    }
}

/// Fill fields still empty after the `<FITSKeyword>` pass from the XISF-native
/// `<Property>` elements (XISF 1.0 reserved ids). A FITSKeyword always wins, so
/// a header that carries both reads as before.
///
/// `Instrument:Camera:Gain` is deliberately not read: it is the conversion gain
/// in e-/ADU, not the camera gain setting that calibration matching needs.
fn fill_from_native_properties(header: &Header, meta: &mut RawFileMetadata) {
    let text = |id: &str| non_empty(header.property_get::<String>(id));
    let num = |id: &str| header.property_get::<f64>(id);
    let int_text = |id: &str| header.property_get::<i64>(id).map(|v| v.to_string());

    meta.exposure = meta.exposure.take().or_else(|| {
        num("Instrument:ExposureTime")
            .or_else(|| num("Instrument:FrameExposureTime"))
            .map(|v| v.to_string())
    });
    meta.filter = meta.filter.take().or_else(|| text("Instrument:Filter:Name"));
    meta.object = meta.object.take().or_else(|| text("Observation:Object:Name"));
    meta.instrume = meta.instrume.take().or_else(|| text("Instrument:Camera:Name"));
    meta.telescop = meta.telescop.take().or_else(|| text("Instrument:Telescope:Name"));
    meta.x_binning = meta.x_binning.take().or_else(|| int_text("Instrument:Camera:XBinning"));
    meta.y_binning = meta.y_binning.take().or_else(|| int_text("Instrument:Camera:YBinning"));
    meta.date_obs = meta.date_obs.take().or_else(|| text("Observation:Time:Start"));
    meta.date_end = meta.date_end.take().or_else(|| text("Observation:Time:End"));
    meta.set_temp_c = meta.set_temp_c.or_else(|| num("Instrument:Sensor:TargetTemperature"));
    meta.ccd_temp_c = meta.ccd_temp_c.or_else(|| num("Instrument:Sensor:Temperature"));
    meta.ra_deg = meta.ra_deg.or_else(|| num("Observation:Center:RA"));
    meta.dec_deg = meta.dec_deg.or_else(|| num("Observation:Center:Dec"));
    meta.observer_lat = meta.observer_lat.or_else(|| num("Observation:Location:Latitude"));
    meta.observer_long = meta.observer_long.or_else(|| num("Observation:Location:Longitude"));
    meta.observer_elev = meta.observer_elev.or_else(|| num("Observation:Location:Elevation"));
}

/// Map header keywords (and, as a fallback, XISF `<Property>` elements) into
/// [`RawFileMetadata`].
///
/// The observer-location fallback chains and RA/DEC decimal-over-sexagesimal
/// precedence are shared value shapes but are intentionally kept as separate
/// keyword lookups (fallback precedence); the field list is necessarily long.
// A struct-literal initializer would be far less readable than these named
// per-field assignments given the multi-keyword fallback chains.
#[allow(clippy::field_reassign_with_default)]
fn parse_header(header: &Header) -> RawFileMetadata {
    let mut meta = RawFileMetadata::default();

    meta.image_typ = non_empty(get_str(header, "IMAGETYP"));
    meta.filter = FILTER_KEYWORDS.iter().find_map(|key| non_empty(get_str(header, key)));
    meta.object = non_empty(get_str(header, "OBJECT"));
    // EXPTIME takes priority; EXPOSURE is the fallback.
    meta.exposure =
        non_empty(get_str(header, "EXPTIME")).or_else(|| non_empty(get_str(header, "EXPOSURE")));
    meta.gain = non_empty(get_str(header, "GAIN"));
    meta.x_binning = non_empty(get_str(header, "XBINNING"));
    meta.y_binning = non_empty(get_str(header, "YBINNING"));
    meta.naxis1 = non_empty(get_str(header, "NAXIS1"));
    meta.naxis2 = non_empty(get_str(header, "NAXIS2"));
    // Native structure of the single `<Image>`; `None` only without one.
    meta.native_geometry = header.image_geometry().map(native_geometry);
    meta.native_geometry_raw = header.image_geometry_raw().map(str::to_owned);
    meta.instrume = non_empty(get_str(header, "INSTRUME"));
    meta.cameraid = non_empty(get_str(header, "CAMERAID"));
    meta.telescop = non_empty(get_str(header, "TELESCOP"));
    meta.date_obs = non_empty(get_str(header, "DATE-OBS"));

    // Stack/integration count: STACKCNT (preferred), then NCOMBINE, then NIMAGES.
    meta.stack_count = get::<u32>(header, "STACKCNT")
        .or_else(|| get::<u32>(header, "NCOMBINE"))
        .or_else(|| get::<u32>(header, "NIMAGES"));

    // ── Extended extracted metadata (spec 041 T062, R-9/R-18) ───────────────
    // Offset / pedestal: OFFSET preferred, BLKLEVEL fallback.
    meta.offset = get::<i64>(header, "OFFSET").or_else(|| get::<i64>(header, "BLKLEVEL"));
    // Temperatures.
    meta.set_temp_c = get(header, "SET-TEMP");
    // CCD-TEMP preferred; DET-TEMP is the DWARF III non-standard fallback.
    meta.ccd_temp_c = get::<f64>(header, "CCD-TEMP").or_else(|| get::<f64>(header, "DET-TEMP"));
    // Pointing: decimal RA/DEC preferred over sexagesimal OBJCTRA/OBJCTDEC.
    meta.ra_deg = get::<f64>(header, "RA")
        .or_else(|| get_str(header, "OBJCTRA").and_then(|s| sexagesimal_ra_to_deg(&s)));
    meta.dec_deg = get::<f64>(header, "DEC")
        .or_else(|| get_str(header, "OBJCTDEC").and_then(|s| sexagesimal_dec_to_deg(&s)));
    // Rotation: ROTATANG (= ROTATOR, mechanical) is the flat-match key;
    // OBJCTROT is the informational sky position angle. Never swap them.
    meta.rotator_angle_deg =
        get::<f64>(header, "ROTATANG").or_else(|| get::<f64>(header, "ROTATOR"));
    meta.rotator_name = non_empty(get_str(header, "ROTNAME"));
    meta.sky_rotation_deg = get(header, "OBJCTROT");
    // Readout mode (optional grouping dim).
    meta.readout_mode = non_empty(get_str(header, "READOUTM"));
    // Optic train inputs. FOCALLEN (FITSKeyword, mm) takes precedence over the
    // XISF native Property (metres → mm). XPIXSZ/PIXSIZE (FITSKeyword, µm)
    // take precedence over the Property (already µm).
    meta.focal_length_mm = get(header, "FOCALLEN").or_else(|| {
        header.property_get::<f64>("Instrument:Telescope:FocalLength").map(|m| m * 1000.0)
    });
    meta.pixel_size_um = get::<f64>(header, "XPIXSZ")
        .or_else(|| get::<f64>(header, "PIXSIZE"))
        .or_else(|| header.property_get::<f64>("Instrument:Sensor:XPixelSize"))
        .or_else(|| header.property_get::<f64>("Image:PixelSize"));
    // Observer location: SITE* preferred, OBSGEO-* then *-OBS fallbacks.
    meta.observer_lat = get::<f64>(header, "SITELAT")
        .or_else(|| get::<f64>(header, "OBSGEO-B"))
        .or_else(|| get::<f64>(header, "LAT-OBS"));
    meta.observer_long = get::<f64>(header, "SITELONG")
        .or_else(|| get::<f64>(header, "OBSGEO-L"))
        .or_else(|| get::<f64>(header, "LONG-OBS"));
    meta.observer_elev = get::<f64>(header, "SITEELEV")
        .or_else(|| get::<f64>(header, "OBSGEO-H"))
        .or_else(|| get::<f64>(header, "ALT-OBS"));
    // Time keywords.
    meta.date_loc = non_empty(get_str(header, "DATE-LOC"));
    meta.date_end = non_empty(get_str(header, "DATE-END"));
    meta.mjd_avg = get(header, "MJD-AVG");
    meta.mjd_obs = get(header, "MJD-OBS");

    fill_from_native_properties(header, &mut meta);

    // Plate-solved WCS pointing (spec 052 P3, FR-012): passthrough keyword
    // reads only — interpretation lives once in
    // `metadata_core::interpret_wcs_pointing`. XISF carries the same
    // FITS-compatible WCS keywords via `<FITSKeyword>`.
    let cd_matrix = match (
        get(header, "CD1_1"),
        get(header, "CD1_2"),
        get(header, "CD2_1"),
        get(header, "CD2_2"),
    ) {
        (Some(a), Some(b), Some(c), Some(d)) => Some([[a, b], [c, d]]),
        _ => None,
    };
    if let Some(wcs) = interpret_wcs_pointing(
        get_str(header, "CTYPE1").as_deref(),
        get_str(header, "CTYPE2").as_deref(),
        get(header, "CRVAL1"),
        get(header, "CRVAL2"),
        cd_matrix,
        true, // XISF is always stored top-down
        get(header, "CROTA2"),
    ) {
        meta.wcs_ra_deg = Some(wcs.ra_deg);
        meta.wcs_dec_deg = Some(wcs.dec_deg);
        meta.wcs_rotation_deg = wcs.rotation_deg;
    }

    meta
}

// ── Test helpers ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// XISF file signature bytes (8-byte `XISF0100` marker), for building test
    /// containers only — `xisf_header::Header` validates this internally.
    const XISF_SIGNATURE: &[u8; 8] = b"XISF0100";

    /// Wrap an XML header in the monolithic XISF preamble: signature, little-
    /// endian header length and reserved bytes.
    fn container(xml: &str) -> Vec<u8> {
        let xml_len = u32::try_from(xml.len()).expect("test XML too large");
        let mut out = Vec::new();
        out.extend_from_slice(XISF_SIGNATURE);
        out.extend_from_slice(&xml_len.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]); // reserved
        out.extend_from_slice(xml.as_bytes());
        out
    }

    /// Build a minimal XISF byte stream with the given FITSKeyword entries.
    ///
    /// `keywords` is a list of `(name, value, comment)` triples.
    fn build_xisf(keywords: &[(&str, &str, &str)]) -> Vec<u8> {
        let mut kw_xml = String::new();
        for (name, value, comment) in keywords {
            kw_xml.push_str("   <FITSKeyword name=\"");
            kw_xml.push_str(name);
            kw_xml.push_str("\" value=\"");
            kw_xml.push_str(value);
            kw_xml.push_str("\" comment=\"");
            kw_xml.push_str(comment);
            kw_xml.push_str("\" />\n");
        }

        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<xisf version="1.0" xmlns="http://www.pixinsight.com/xisf">
 <Image geometry="4144:2822:1" sampleFormat="Float32" >
{kw_xml}
 </Image>
</xisf>"#
        );
        container(&xml)
    }

    /// Build an XISF byte stream with explicit `<Property>` and `<FITSKeyword>`
    /// blocks. `properties` is `(id, type, value)`; `keywords` is
    /// `(name, value, comment)`.
    fn build_xisf_full(
        properties: &[(&str, &str, &str)],
        keywords: &[(&str, &str, &str)],
    ) -> Vec<u8> {
        use std::fmt::Write as _;
        let mut body = String::new();
        for (id, ty, value) in properties {
            let _ = writeln!(body, "  <Property id=\"{id}\" type=\"{ty}\" value=\"{value}\"/>");
        }
        for (name, value, comment) in keywords {
            let _ = writeln!(
                body,
                "  <FITSKeyword name=\"{name}\" value=\"{value}\" comment=\"{comment}\" />"
            );
        }
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<xisf version="1.0" xmlns="http://www.pixinsight.com/xisf">
 <Image geometry="4144:2822:1" sampleFormat="Float32" >
{body} </Image>
</xisf>"#
        );
        container(&xml)
    }

    /// Build an XISF header with one `<Image>` per entry of `images`, carrying
    /// that `geometry` attribute (or none). `keywords` are `(name, value)`
    /// pairs on the first image, or directly under `<xisf>` without images.
    fn build_xisf_images(images: &[Option<&str>], keywords: &[(&str, &str)]) -> Vec<u8> {
        use std::fmt::Write as _;
        let mut keyword_xml = String::new();
        for (name, value) in keywords {
            let _ = writeln!(
                keyword_xml,
                "  <FITSKeyword name=\"{name}\" value=\"{value}\" comment=\"\" />"
            );
        }
        let mut body = String::new();
        if images.is_empty() {
            body.push_str(&keyword_xml);
        }
        for (index, geometry) in images.iter().enumerate() {
            body.push_str(" <Image sampleFormat=\"UInt16\" colorSpace=\"Gray\"");
            if let Some(geometry) = geometry {
                let _ = write!(body, " geometry=\"{geometry}\"");
            }
            body.push_str(">\n");
            if index == 0 {
                body.push_str(&keyword_xml);
            }
            body.push_str(" </Image>\n");
        }
        container(&format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\">\n{body}</xisf>"
        ))
    }

    /// Parse a built XISF byte stream via the real `Header::parse` +
    /// [`parse_header`] path.
    fn parse(data: &[u8]) -> RawFileMetadata {
        let header = Header::parse(data).unwrap();
        parse_header(&header)
    }

    #[test]
    fn parses_imagetyp_light() {
        let data = build_xisf(&[("IMAGETYP", "'Light Frame'", "frame type")]);
        let meta = parse(&data);
        assert_eq!(meta.image_typ, Some("Light Frame".to_owned()));
    }

    #[test]
    fn parses_imagetyp_dark() {
        let data = build_xisf(&[("IMAGETYP", "'Dark Frame'", "")]);
        let meta = parse(&data);
        assert_eq!(meta.image_typ, Some("Dark Frame".to_owned()));
    }

    #[test]
    fn parses_filter_and_object() {
        let data = build_xisf(&[
            ("FILTER", "'Ha      '", "filter name"),
            ("OBJECT", "'NGC 7000'", "target"),
        ]);
        let meta = parse(&data);
        assert_eq!(meta.filter, Some("Ha".to_owned()));
        assert_eq!(meta.object, Some("NGC 7000".to_owned()));
    }

    #[test]
    fn reads_filter_from_each_alias_alone() {
        for key in ["INSFLNAM", "FILT-1", "FILTNAM", "FILTNAME"] {
            let data = build_xisf(&[(key, "'Ha      '", "")]);
            assert_eq!(parse(&data).filter, Some("Ha".to_owned()), "{key}");
        }
    }

    #[test]
    fn filter_wins_over_aliases_and_empty_falls_through() {
        let data = build_xisf(&[("FILT-1", "'L       '", ""), ("FILTER", "'OIII    '", "")]);
        assert_eq!(parse(&data).filter, Some("OIII".to_owned()));
        let data = build_xisf(&[("FILTER", "'        '", ""), ("FILT-1", "'L       '", "")]);
        assert_eq!(parse(&data).filter, Some("L".to_owned()));
    }

    #[test]
    fn parses_exptime() {
        let data = build_xisf(&[("EXPTIME", "300.0", "exposure in seconds")]);
        let meta = parse(&data);
        assert_eq!(meta.exposure, Some("300.0".to_owned()));
    }

    #[test]
    fn parses_gain_and_binning() {
        let data = build_xisf(&[
            ("GAIN", "100", "camera gain"),
            ("XBINNING", "1", ""),
            ("YBINNING", "1", ""),
        ]);
        let meta = parse(&data);
        assert_eq!(meta.gain, Some("100".to_owned()));
        assert_eq!(meta.x_binning, Some("1".to_owned()));
        assert_eq!(meta.y_binning, Some("1".to_owned()));
    }

    #[test]
    fn parses_instrume_telescop() {
        let data = build_xisf(&[
            ("INSTRUME", "'ZWO ASI2600MM Pro'", "camera"),
            ("TELESCOP", "'AT130-EDT'", "scope"),
        ]);
        let meta = parse(&data);
        assert_eq!(meta.instrume, Some("ZWO ASI2600MM Pro".to_owned()));
        assert_eq!(meta.telescop, Some("AT130-EDT".to_owned()));
    }

    #[test]
    fn parses_date_obs() {
        let data = build_xisf(&[("DATE-OBS", "'2025-10-10T22:15:00'", "")]);
        let meta = parse(&data);
        assert_eq!(meta.date_obs, Some("2025-10-10T22:15:00".to_owned()));
    }

    #[test]
    fn missing_keywords_return_none() {
        let data = build_xisf(&[]);
        let meta = parse(&data);
        assert!(meta.image_typ.is_none());
        assert!(meta.filter.is_none());
        assert!(meta.object.is_none());
    }

    #[test]
    fn bad_signature_returns_error() {
        // Exercises the local extract() -> map_err() path (not
        // Header::parse() in isolation) so a regression in this crate's
        // error mapping — e.g. `map_err` dropped or misrouting the
        // signature-failure variant — is actually caught.
        let mut data = build_xisf(&[]);
        data[0..8].copy_from_slice(b"NOTXISF!");

        let path = std::env::temp_dir()
            .join(format!("xisf_bad_signature_test_{}.xisf", std::process::id()));
        std::fs::write(&path, &data).expect("write test fixture");

        let result = XisfExtractor.extract(&path);
        let _ = std::fs::remove_file(&path);

        match result {
            Err(MetadataExtractError::Io { .. }) => {}
            other => panic!("expected Io error for bad signature, got {other:?}"),
        }
    }

    #[test]
    fn extractor_supports_exactly_the_xisf_extension() {
        let extractor = XisfExtractor;
        assert!(extractor.supports_extension("xisf"));
        for rejected in ["fits", "fit", "fts", "ser", ""] {
            assert!(!extractor.supports_extension(rejected), "{rejected}");
        }
    }

    // ── Extended extracted metadata (spec 041 T062) ───────────────────────────

    fn approx(a: Option<f64>, b: f64) {
        let v = a.expect("expected Some");
        assert!((v - b).abs() < 1e-4, "expected {b}, got {v}");
    }

    #[test]
    fn parses_extended_fits_keywords() {
        let data = build_xisf(&[
            ("OFFSET", "20", ""),
            ("SET-TEMP", "0.0", ""),
            ("CCD-TEMP", "0.2", ""),
            ("READOUTM", "'Low Noise'", ""),
            ("ROTATANG", "12.4320640563965", ""),
            ("OBJCTROT", "12.43", ""),
            ("ROTNAME", "'Manual Rotator + OAG'", ""),
            ("FOCALLEN", "525.0", ""),
            ("XPIXSZ", "3.76", ""),
        ]);
        let meta = parse(&data);
        assert_eq!(meta.offset, Some(20));
        approx(meta.set_temp_c, 0.0);
        approx(meta.ccd_temp_c, 0.2);
        assert_eq!(meta.readout_mode.as_deref(), Some("Low Noise"));
        approx(meta.rotator_angle_deg, 12.432_064);
        approx(meta.sky_rotation_deg, 12.43);
        assert_eq!(meta.rotator_name.as_deref(), Some("Manual Rotator + OAG"));
        approx(meta.focal_length_mm, 525.0);
        approx(meta.pixel_size_um, 3.76);
    }

    #[test]
    fn prefers_decimal_ra_dec_over_sexagesimal() {
        // Real NINA XISF: both decimal RA/DEC and quoted OBJCTRA/OBJCTDEC present.
        let data = build_xisf(&[
            ("RA", "83.74159794045094", ""),
            ("DEC", "-5.34226120604197", ""),
            ("OBJCTRA", "'5 34 57.984'", ""),
            ("OBJCTDEC", "'-5 20 32.14'", ""),
        ]);
        let meta = parse(&data);
        approx(meta.ra_deg, 83.741_598);
        approx(meta.dec_deg, -5.342_261);
    }

    #[test]
    fn falls_back_to_sexagesimal_ra_dec() {
        let data =
            build_xisf(&[("OBJCTRA", "'5 34 57.984'", ""), ("OBJCTDEC", "'-5 20 32.14'", "")]);
        let meta = parse(&data);
        approx(meta.ra_deg, 83.7416);
        approx(meta.dec_deg, -5.342_261);
    }

    #[test]
    fn focal_length_property_converts_metres_to_mm() {
        // No FOCALLEN FITSKeyword → Property fallback (metres → mm).
        let data =
            build_xisf_full(&[("Instrument:Telescope:FocalLength", "Float64", "0.835784")], &[]);
        let meta = parse(&data);
        approx(meta.focal_length_mm, 835.784);
    }

    #[test]
    fn fits_keyword_focallen_wins_over_property() {
        // Both present: FITSKeyword (mm) takes precedence over Property (metres).
        let data = build_xisf_full(
            &[("Instrument:Telescope:FocalLength", "Float64", "0.835784")],
            &[("FOCALLEN", "835.78444", "mm")],
        );
        let meta = parse(&data);
        approx(meta.focal_length_mm, 835.784_44);
    }

    #[test]
    fn pixel_size_property_image_pixelsize() {
        let data = build_xisf_full(&[("Image:PixelSize", "Float64", "3.76")], &[]);
        let meta = parse(&data);
        approx(meta.pixel_size_um, 3.76);
    }

    /// Header shaped like a PixInsight WBPP master dark (ASI2600MM, bead
    /// astro_plan-19e13): gain, offset and set temperature are absent from the
    /// header; the exposure, camera and time live in FITSKeywords and
    /// native Properties. `Instrument:Camera:Gain` is e-/ADU, not the gain setting.
    fn wbpp_master_dark() -> Vec<u8> {
        build_xisf_full(
            &[
                ("Instrument:Camera:Name", "String", "ZWO ASI2600MM Pro"),
                ("Instrument:Camera:Gain", "Float32", "0.2429"),
                ("Instrument:Camera:XBinning", "Int32", "2"),
                ("Instrument:Camera:YBinning", "Int32", "2"),
                ("Instrument:ExposureTime", "Float32", "300"),
                ("Instrument:Sensor:XPixelSize", "Float32", "3.76"),
                ("Instrument:Sensor:Temperature", "Float32", "-9.8"),
                ("Instrument:Sensor:TargetTemperature", "Float32", "-10"),
                ("Instrument:Filter:Name", "String", "Ha"),
                ("Instrument:Telescope:Name", "String", "RedCat 51"),
                ("Observation:Object:Name", "String", "NGC 7000"),
                ("Observation:Center:RA", "Float64", "314.7"),
                ("Observation:Center:Dec", "Float64", "44.3"),
                ("Observation:Time:Start", "TimePoint", "2025-10-17T19:23:39.413Z"),
                ("Observation:Time:End", "TimePoint", "2025-10-17T19:28:39.413Z"),
                ("Observation:Location:Latitude", "Float64", "52.1"),
                ("Observation:Location:Longitude", "Float64", "5.2"),
                ("Observation:Location:Elevation", "Float64", "12"),
            ],
            &[("IMAGETYP", "'Master Dark'", "")],
        )
    }

    #[test]
    fn wbpp_master_reads_native_properties_when_keywords_are_absent() {
        let meta = parse(&wbpp_master_dark());
        assert_eq!(meta.image_typ.as_deref(), Some("Master Dark"));
        assert_eq!(meta.exposure.as_deref(), Some("300"));
        assert_eq!(meta.instrume.as_deref(), Some("ZWO ASI2600MM Pro"));
        assert_eq!(meta.telescop.as_deref(), Some("RedCat 51"));
        assert_eq!(meta.filter.as_deref(), Some("Ha"));
        assert_eq!(meta.object.as_deref(), Some("NGC 7000"));
        assert_eq!(meta.x_binning.as_deref(), Some("2"));
        assert_eq!(meta.y_binning.as_deref(), Some("2"));
        approx(meta.pixel_size_um, 3.76);
        approx(meta.ccd_temp_c, -9.8);
        approx(meta.set_temp_c, -10.0);
        approx(meta.ra_deg, 314.7);
        approx(meta.dec_deg, 44.3);
        approx(meta.observer_lat, 52.1);
        approx(meta.observer_long, 5.2);
        approx(meta.observer_elev, 12.0);
        assert_eq!(meta.date_obs.as_deref(), Some("2025-10-17T19:23:39.413Z"));
        assert_eq!(meta.date_end.as_deref(), Some("2025-10-17T19:28:39.413Z"));
    }

    #[test]
    fn wbpp_master_gain_offset_and_set_temp_come_from_the_file_name_and_are_marked() {
        let name = "masterDark_BIN-2_EXPOSURE-300.00s_GAIN-100_SET-TEMP--10.0_OFFSET-50.xisf";
        let meta = XisfExtractor
            .extract_from_prefix(Path::new(name), &wbpp_master_dark())
            .unwrap()
            .unwrap();
        assert_eq!(meta.gain.as_deref(), Some("100"));
        assert_eq!(meta.offset, Some(50));
        approx(meta.set_temp_c, -10.0); // the Property value is the same here
        assert!(meta.path_sourced.contains(&metadata_core::MatchField::Gain));
        assert!(meta.path_sourced.contains(&metadata_core::MatchField::Offset));
        assert!(!meta.path_sourced.contains(&metadata_core::MatchField::Exposure));
    }

    /// `parse` then the file-name step under an explicit config, as
    /// `extract_from_prefix` does under the active one, so the test does not
    /// touch process-wide state.
    fn parse_named(data: &[u8], name: &str, over: bool) -> RawFileMetadata {
        let mut meta = parse(data);
        let config = metadata_core::KeywordMatching {
            path_overrides_header: over,
            ..metadata_core::KeywordMatching::default()
        };
        metadata_core::keyword_matching::apply_path_keywords(&mut meta, Path::new(name), &config);
        meta
    }

    /// One file whose exposure is in the FITS keyword (120), the Property
    /// (300) and the name (60), or only in some of them.
    fn exposure_in(keyword: bool, property: bool) -> Vec<u8> {
        build_xisf_full(
            &if property { vec![("Instrument:ExposureTime", "Float32", "300")] } else { vec![] },
            &if keyword { vec![("EXPTIME", "120", "")] } else { vec![] },
        )
    }

    #[test]
    fn precedence_is_keyword_then_property_then_file_name() {
        let name = "dark_EXPOSURE-60s.xisf";
        let all = parse_named(&exposure_in(true, true), name, false);
        assert_eq!(all.exposure.as_deref(), Some("120"), "the FITS keyword wins");
        let no_keyword = parse_named(&exposure_in(false, true), name, false);
        assert_eq!(no_keyword.exposure.as_deref(), Some("300"), "the Property beats the name");
        let name_only = parse_named(&exposure_in(false, false), name, false);
        assert_eq!(name_only.exposure.as_deref(), Some("60"), "the name fills what is empty");
        assert!(all.path_sourced.is_empty() && no_keyword.path_sourced.is_empty());
        assert_eq!(name_only.path_sourced, vec![metadata_core::MatchField::Exposure]);
    }

    #[test]
    fn path_override_puts_the_file_name_above_keyword_and_property() {
        let name = "dark_EXPOSURE-60s.xisf";
        for (keyword, property) in [(true, true), (false, true), (false, false)] {
            let meta = parse_named(&exposure_in(keyword, property), name, true);
            assert_eq!(
                meta.exposure.as_deref(),
                Some("60"),
                "keyword {keyword}, property {property}"
            );
            assert_eq!(meta.path_sourced, vec![metadata_core::MatchField::Exposure]);
        }
    }

    #[test]
    fn a_property_that_differs_from_the_file_name_wins_unless_override_is_on() {
        let data = wbpp_master_dark(); // TargetTemperature Property -10
        let name = "masterDark_SET-TEMP--5.0.xisf";
        let kept = parse_named(&data, name, false);
        approx(kept.set_temp_c, -10.0);
        assert!(!kept.path_sourced.contains(&metadata_core::MatchField::SetTemp));
        let replaced = parse_named(&data, name, true);
        approx(replaced.set_temp_c, -5.0);
        assert!(replaced.path_sourced.contains(&metadata_core::MatchField::SetTemp));
    }

    #[test]
    fn camera_gain_property_is_electrons_per_adu_not_the_gain_setting() {
        let meta = parse(&wbpp_master_dark());
        assert_eq!(meta.gain, None);
    }

    #[test]
    fn fits_keywords_win_over_native_properties() {
        let data = build_xisf_full(
            &[
                ("Instrument:ExposureTime", "Float32", "300"),
                ("Instrument:Camera:Name", "String", "from property"),
            ],
            &[("EXPTIME", "120", ""), ("INSTRUME", "'from keyword'", "")],
        );
        let meta = parse(&data);
        assert_eq!(meta.exposure.as_deref(), Some("120"));
        assert_eq!(meta.instrume.as_deref(), Some("from keyword"));
    }

    #[test]
    fn observer_location_and_time_keywords() {
        let data = build_xisf(&[
            ("SITELAT", "24.839", ""),
            ("SITELONG", "55.383", ""),
            ("SITEELEV", "101.0", ""),
            ("DATE-LOC", "'2025-10-17T19:23:39.413'", ""),
            ("DATE-END", "'2025-10-17T19:24:09.413'", ""),
            ("MJD-AVG", "60965.0", ""),
            ("MJD-OBS", "60965.5", ""),
        ]);
        let meta = parse(&data);
        approx(meta.observer_lat, 24.839);
        approx(meta.observer_long, 55.383);
        approx(meta.observer_elev, 101.0);
        assert_eq!(meta.date_loc.as_deref(), Some("2025-10-17T19:23:39.413"));
        assert_eq!(meta.date_end.as_deref(), Some("2025-10-17T19:24:09.413"));
        approx(meta.mjd_avg, 60965.0);
        approx(meta.mjd_obs, 60965.5);
    }

    #[test]
    fn extended_fields_absent_are_none() {
        let data = build_xisf(&[("IMAGETYP", "'Light Frame'", "")]);
        let meta = parse(&data);
        assert!(meta.offset.is_none());
        assert!(meta.ra_deg.is_none());
        assert!(meta.rotator_angle_deg.is_none());
        assert!(meta.focal_length_mm.is_none());
        assert!(meta.pixel_size_um.is_none());
        assert!(meta.observer_lat.is_none());
        assert!(meta.mjd_avg.is_none());
    }

    // ── WCS plate-solved pointing (spec 052 P3) ───────────────────────────────

    #[test]
    fn parses_wcs_pointing_with_cd_matrix() {
        let data = build_xisf(&[
            ("CTYPE1", "'RA---TAN'", ""),
            ("CTYPE2", "'DEC--TAN'", ""),
            ("CRVAL1", "10.684708", ""),
            ("CRVAL2", "41.26875", ""),
            ("CD1_1", "-0.0001935", ""),
            ("CD1_2", "0.0", ""),
            ("CD2_1", "0.0", ""),
            ("CD2_2", "-0.0001935", ""),
        ]);
        let meta = parse(&data);
        approx(meta.wcs_ra_deg, 10.684_708);
        approx(meta.wcs_dec_deg, 41.268_75);
        // XISF is top-down: +y points South for a north-up frame.
        approx(meta.wcs_rotation_deg, 0.0);
    }

    #[test]
    fn wcs_pointing_absent_without_equatorial_ctype() {
        let data = build_xisf(&[("CRVAL1", "10.0", ""), ("CRVAL2", "20.0", "")]);
        let meta = parse(&data);
        assert!(meta.wcs_ra_deg.is_none());
    }

    // ── Native <Image geometry> (spec 064) ────────────────────────────────────

    fn native(images: &[Option<&str>], keywords: &[(&str, &str)]) -> RawFileMetadata {
        parse(&build_xisf_images(images, keywords))
    }

    #[test]
    fn planar_geometry_gives_dimensions_without_naxis_keywords() {
        let meta = native(&[Some("4:4:1")], &[]);
        assert_eq!(
            meta.native_geometry,
            Some(NativeGeometry::Planar { width: 4, height: 4, channels: 1 })
        );
        assert_eq!(meta.native_geometry_raw.as_deref(), Some("4:4:1"));
        assert_eq!((meta.naxis1, meta.naxis2), (None, None), "no keyword is invented");
    }

    #[test]
    fn native_geometry_is_kept_apart_from_conflicting_naxis_keywords() {
        let meta = native(&[Some("6248:4176:3")], &[("NAXIS1", "8"), ("NAXIS2", "8")]);
        assert_eq!(
            meta.native_geometry,
            Some(NativeGeometry::Planar { width: 6248, height: 4176, channels: 3 })
        );
        assert_eq!(meta.naxis1.as_deref(), Some("8"), "copied keyword stays raw evidence");
        assert_eq!(meta.naxis2.as_deref(), Some("8"));
    }

    #[test]
    fn non_planar_or_multiple_images_are_unsupported_not_projected() {
        for geometry in ["4:4:2:1", "16:1"] {
            let meta = native(&[Some(geometry)], &[("NAXIS1", "4"), ("NAXIS2", "4")]);
            assert_eq!(meta.native_geometry, Some(NativeGeometry::Unsupported), "{geometry}");
            assert_eq!(meta.native_geometry_raw.as_deref(), Some(geometry));
            assert_eq!(meta.naxis1.as_deref(), Some("4"), "keywords stay evidence only");
        }
        let meta = native(&[Some("4:4:1"), Some("8:8:1")], &[]);
        assert_eq!(meta.native_geometry, Some(NativeGeometry::Unsupported));
        assert_eq!(meta.native_geometry_raw, None, "no image is chosen");
    }

    #[test]
    fn invalid_or_missing_geometry_is_malformed_never_zero() {
        for geometry in
            ["0:4:1", "4:4:0", "-4:4:1", "4:x:1", "4.0:4:1", "4", "4::1", "4294967296:4:1", ""]
        {
            let meta = native(&[Some(geometry)], &[]);
            assert_eq!(meta.native_geometry, Some(NativeGeometry::Malformed), "{geometry:?}");
            assert_eq!(meta.native_geometry_raw.as_deref(), Some(geometry), "verbatim evidence");
        }
        let missing = native(&[None], &[("NAXIS1", "4"), ("NAXIS2", "4")]);
        assert_eq!(missing.native_geometry, Some(NativeGeometry::Malformed));
        assert_eq!(missing.native_geometry_raw, None);
    }

    #[test]
    fn header_without_image_element_has_no_native_geometry() {
        let meta = native(&[], &[("NAXIS1", "4"), ("NAXIS2", "4")]);
        assert_eq!(meta.native_geometry, None);
        assert_eq!(meta.native_geometry_raw, None);
        assert_eq!(meta.naxis1.as_deref(), Some("4"), "keywords remain the only evidence");
    }

    #[test]
    fn extractor_reads_native_geometry_and_wcs_from_a_real_file_without_writing() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<xisf version="1.0" xmlns="http://www.pixinsight.com/xisf">
 <Image geometry="4:4:1" sampleFormat="UInt16" colorSpace="Gray" location="attachment:4096:32">
  <FITSKeyword name="IMAGETYP" value="'LIGHT'" comment="" />
  <FITSKeyword name="CTYPE1" value="'RA---TAN'" comment="" />
  <FITSKeyword name="CTYPE2" value="'DEC--TAN'" comment="" />
  <FITSKeyword name="CRVAL1" value="314.68" comment="" />
  <FITSKeyword name="CRVAL2" value="44.53" comment="" />
 </Image>
</xisf>"#;
        let mut data = container(xml);
        assert!(data.len() <= 4096, "header fits before the attachment");
        data.resize(4096, 0);
        for pixel in 0_u16..16 {
            data.extend_from_slice(&pixel.to_le_bytes());
        }
        let path = std::env::temp_dir()
            .join(format!("xisf_native_geometry_test_{}.xisf", std::process::id()));
        std::fs::write(&path, &data).expect("write test fixture");

        let result = XisfExtractor.extract(&path);
        let after = std::fs::read(&path);
        let _ = std::fs::remove_file(&path);

        let meta = result.expect("readable header").expect("xisf extension");
        assert_eq!(
            meta.native_geometry,
            Some(NativeGeometry::Planar { width: 4, height: 4, channels: 1 })
        );
        assert_eq!(meta.image_typ.as_deref(), Some("LIGHT"));
        approx(meta.wcs_ra_deg, 314.68);
        approx(meta.wcs_dec_deg, 44.53);
        assert_eq!((meta.naxis1, meta.naxis2), (None, None));
        assert_eq!(after.expect("fixture still readable"), data, "source bytes unchanged");
    }
}
