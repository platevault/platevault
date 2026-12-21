use super::*;
use platevault_core::solver::{CancelFlag, Parity, SolveHints};

fn req(stars: Vec<DetectedStar>) -> SolveRequest {
    SolveRequest {
        input: SolveInput::Stars(stars),
        width_px: 1800,
        height_px: 1200,
        hints: SolveHints {
            ra_deg: Some(83.8),
            dec_deg: Some(-5.4),
            scale_estimate_arcsec_per_px: Some(6.0),
            ..SolveHints::default()
        },
        time_budget: Duration::from_secs(30),
        cancel: None,
        hinted_only: true,
    }
}

#[test]
fn missing_catalogue_is_unavailable() {
    let r = SeizaSolver::open(Path::new("/nonexistent/stars.bin"));
    assert!(matches!(r, Err(SolveError::Unavailable(_))));
}

#[test]
fn hint_for_uses_request_values_only() {
    let h = hint_for(&req(vec![]));
    assert_eq!(h.center, (83.8, -5.4));
    assert_eq!(h.scale_arcsec_px, 6.0);
    assert_eq!(h.scale_tolerance, SCALE_TOLERANCE);
    assert_eq!(h.radius_deg, DEFAULT_RADIUS_DEG);
}

#[test]
fn hint_for_scale_range_becomes_midpoint_and_tolerance() {
    let mut r = req(vec![]);
    r.hints.scale_estimate_arcsec_per_px = None;
    r.hints.scale_min_arcsec_per_px = Some(4.0);
    r.hints.scale_max_arcsec_per_px = Some(6.0);
    let h = hint_for(&r);
    assert!((h.scale_arcsec_px - 5.0).abs() < 1e-12);
    assert!((h.scale_tolerance - 0.2).abs() < 1e-12);
}

/// Seiza's own constructor, both parities and both row orders, against the
/// convention in `platevault_core::solver`. Seiza's `flipped = false` gives
/// det(CD) > 0, which is Normal for a top-down store and Flipped bottom-up.
#[test]
fn convert_applies_row_order_to_seiza_wcs() {
    let dims = (1800, 1200);
    let (cx, cy) = image_center(dims.0, dims.1);
    for flipped in [false, true] {
        for seiza_rot in [0.0, 30.0, 90.0, -120.0] {
            let wcs =
                Wcs::from_center_scale_rotation((83.8, -5.4), (cx, cy), 6.0, seiza_rot, flipped);
            // seiza_rot is the angle of +y from south toward east, so the
            // stored +y axis has PA 180 - seiza_rot.
            let pa_y = 180.0 - seiza_rot;
            for (rows, top_shift) in [(RowOrder::TopDown, 180.0), (RowOrder::BottomUp, 0.0)] {
                let sol = convert(&wcs, dims, rows, 100, 1e-20);
                let want = (pa_y + top_shift).rem_euclid(360.0);
                let d = (sol.rotation_deg - want).rem_euclid(360.0);
                assert!(
                    d < 1e-6 || 360.0 - d < 1e-6,
                    "flipped={flipped} rot={seiza_rot} {rows:?}: {} vs {want}",
                    sol.rotation_deg
                );
                let normal = (rows == RowOrder::TopDown) != flipped;
                assert_eq!(sol.parity == Parity::Normal, normal, "flipped={flipped} {rows:?}");
                assert!((sol.ra_deg - 83.8).abs() < 1e-6 && (sol.dec_deg + 5.4).abs() < 1e-6);
                assert!((sol.pixel_scale_arcsec_per_px - 6.0).abs() < 1e-6);
                assert_eq!(sol.confidence, Some(1.0));
            }
        }
    }
}

#[test]
fn convert_wraps_ra_into_range_and_maps_confidence() {
    let dims = (100, 100);
    let (cx, cy) = image_center(dims.0, dims.1);
    let wcs = Wcs::from_center_scale_rotation((359.9, 10.0), (cx, cy), 6.0, 0.0, false);
    let sol = convert(&wcs, dims, RowOrder::TopDown, 7, 0.25);
    assert!((0.0..360.0).contains(&sol.ra_deg));
    assert!((sol.ra_deg - 359.9).abs() < 1e-6);
    assert_eq!(sol.match_count, Some(7));
    assert_eq!(sol.confidence, Some(0.75));
}

#[test]
fn fits_roworder_is_read_from_the_header() {
    fn card(text: &str) -> Vec<u8> {
        let mut c = text.as_bytes().to_vec();
        c.resize(80, b' ');
        c
    }
    let dir = tempfile::tempdir().expect("tempdir");
    for (value, top_down) in [("'TOP-DOWN'", true), ("'BOTTOM-UP'", false)] {
        let mut data = card("SIMPLE  =                    T");
        data.extend(card(&format!("ROWORDER= {value}")));
        data.extend(card("END"));
        data.resize(2880, b' ');
        let path = dir.path().join(format!("f{top_down}.fits"));
        std::fs::write(&path, &data).expect("write");
        let want = if top_down { RowOrder::TopDown } else { RowOrder::BottomUp };
        assert_eq!(row_order_of(&path), want, "{value}");
    }
    let no_key = dir.path().join("none.fits");
    let mut data = card("SIMPLE  =                    T");
    data.extend(card("END"));
    data.resize(2880, b' ');
    std::fs::write(&no_key, &data).expect("write");
    assert_eq!(row_order_of(&no_key), RowOrder::BottomUp);
    assert_eq!(row_order_of(Path::new("a.xisf")), RowOrder::TopDown);
}

#[test]
fn solver_refuses_blind_requests_and_preset_cancel() {
    // Needs a real catalogue to construct; use the env path when present.
    let Some(path) = std::env::var_os("PLATEVAULT_SEIZA_CATALOG") else { return };
    let solver = SeizaSolver::open(Path::new(&path)).expect("open catalogue");
    let mut blind = req(vec![DetectedStar { x: 1.0, y: 1.0, flux: 1.0 }]);
    blind.hinted_only = false;
    assert!(matches!(solver.solve(&blind), Err(SolveError::InvalidInput(_))));
    let flag = CancelFlag::new();
    flag.cancel();
    let mut cancelled = req(vec![DetectedStar { x: 1.0, y: 1.0, flux: 1.0 }]);
    cancelled.cancel = Some(flag);
    assert_eq!(solver.solve(&cancelled), Err(SolveError::Cancelled));
}
