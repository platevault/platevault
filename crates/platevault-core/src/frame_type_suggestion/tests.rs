use super::*;

fn suggested(measured: Measured) -> Suggestion {
    suggest(measured).unwrap()
}

fn empty(median: f64, min: f64, max: f64, samples: usize) -> Measured {
    Measured {
        level: LevelSample { median, min, max, samples, full_scale: Some(65535.0) },
        exposure_s: Some(0.0),
        camera_min_exposure_s: None,
    }
}

#[test]
fn an_empty_measurement_is_no_suggestion() {
    let reason = suggest(empty(f64::NAN, f64::NAN, f64::NAN, 0)).unwrap_err();
    assert!(reason.contains("no valid"), "{reason}");
}

#[test]
fn fewer_than_the_sampler_floor_is_no_suggestion() {
    let bright = |samples| Measured {
        level: LevelSample {
            median: 65535.0,
            min: 65535.0,
            max: 65535.0,
            samples,
            full_scale: None,
        },
        exposure_s: Some(0.0),
        camera_min_exposure_s: None,
    };
    for samples in [1, MIN_VALID_SAMPLES - 1] {
        let reason = suggest(bright(samples)).unwrap_err();
        assert!(reason.contains(&format!("{samples} samples")), "{reason}");
    }
    let suggestion = suggest(bright(MIN_VALID_SAMPLES)).unwrap();
    assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
}

#[test]
fn a_nan_measurement_is_no_suggestion() {
    assert!(suggest(empty(f64::NAN, f64::NAN, f64::NAN, 4096)).is_err());
    assert!(suggest(empty(f64::NAN, 0.0, 100.0, 4096)).is_err());
    assert!(suggest(empty(50.0, f64::NEG_INFINITY, 100.0, 4096)).is_err());
    assert!(suggest(empty(50.0, 0.0, f64::INFINITY, 4096)).is_err());
    assert!(suggest(empty(150.0, 0.0, 100.0, 4096)).is_err());
}

#[test]
fn a_valid_low_level_at_zero_exposure_is_still_a_bias() {
    let suggestion = suggest(empty(50.0, 40.0, 60.0, 4096)).unwrap();
    assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Bias));
}

fn level(median: f64, max: f64, full_scale: Option<f64>) -> LevelSample {
    LevelSample { median, min: median * 0.9, max, samples: 4096, full_scale }
}

fn raw(median: f64, exposure_s: Option<f64>) -> Measured {
    Measured {
        level: level(median, median * 1.3, Some(65535.0)),
        exposure_s,
        camera_min_exposure_s: None,
    }
}

#[test]
fn at_or_above_40_percent_is_a_high_confidence_flat_with_the_level_as_reason() {
    let suggestion = suggested(raw(0.51 * 65535.0, Some(0.5)));
    assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
    assert_eq!(suggestion.confidence, Confidence::High);
    assert!(suggestion.reason.contains("51.0%"), "{}", suggestion.reason);
    assert!(suggestion.reason.contains("0.5 s"), "{}", suggestion.reason);
    assert!(suggestion.preselect());
}

#[test]
fn the_flat_threshold_is_a_lower_bound_not_a_window() {
    let boundary = suggested(raw(0.40 * 65535.0, Some(2.0)));
    assert_eq!(boundary.verdict, Verdict::Type(SuggestedFrameType::Flat));
    let bright = suggested(raw(0.92 * 65535.0, Some(2.0)));
    assert_eq!(bright.verdict, Verdict::Type(SuggestedFrameType::Flat));
    assert_eq!(bright.confidence, Confidence::High);
}

#[test]
fn a_flat_level_without_an_exposure_is_still_a_flat() {
    let suggestion = suggested(raw(0.5 * 65535.0, None));
    assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
    assert_eq!(suggestion.confidence, Confidence::High);
}

#[test]
fn a_flat_level_at_a_long_exposure_is_a_flat_whose_reason_says_so() {
    let suggestion = suggested(raw(0.5 * 65535.0, Some(300.0)));
    assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
    assert_eq!(suggestion.confidence, Confidence::High);
    assert!(suggestion.reason.contains("unusually long"), "{}", suggestion.reason);
}

#[test]
fn integers_scaled_into_the_unit_range_are_normalized() {
    // I16 with BZERO 0.5 and BSCALE 1/65535: full scale 1.0.
    let suggestion = suggested(Measured {
        level: LevelSample {
            median: 0.03,
            min: 0.01,
            max: 0.8,
            samples: 4096,
            full_scale: Some(1.0),
        },
        exposure_s: Some(2.0),
        camera_min_exposure_s: None,
    });
    assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
}

#[test]
fn a_nonpositive_full_scale_suggests_nothing_in_particular() {
    // I16 with BZERO -32768: the scaled maximum is -1.
    let suggestion = suggested(Measured {
        level: LevelSample {
            median: -500.0,
            min: -600.0,
            max: -400.0,
            samples: 4096,
            full_scale: Some(-1.0),
        },
        exposure_s: Some(1.0),
        camera_min_exposure_s: None,
    });
    assert_eq!(suggestion.confidence, Confidence::Low);
    assert_eq!(suggestion.candidates().len(), 4);
    assert!(!suggestion.preselect());
    assert!(suggestion.median_fraction.is_none());
}

#[test]
fn unit_range_data_in_a_wider_integer_container_is_normalized() {
    // I16 with BSCALE 1/1024: full scale about 32, values 0.5.
    let suggestion = suggested(Measured {
        level: LevelSample {
            median: 0.5,
            min: 0.5,
            max: 0.5,
            samples: 4096,
            full_scale: Some(32.0),
        },
        exposure_s: Some(1.0),
        camera_min_exposure_s: None,
    });
    assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
}

#[test]
fn negative_float_data_is_not_called_normalized() {
    let suggestion = suggested(Measured {
        level: LevelSample { median: -5.0, min: -20.0, max: -1.0, samples: 4096, full_scale: None },
        exposure_s: Some(120.0),
        camera_min_exposure_s: None,
    });
    assert_ne!(suggestion.verdict, Verdict::MasterOrProcessed);
}

#[test]
fn the_20_to_40_percent_dead_zone_is_low_confidence_flat_or_light() {
    let suggestion = suggested(raw(0.30 * 65535.0, Some(1.0)));
    assert_eq!(
        suggestion.verdict,
        Verdict::OneOf(vec![SuggestedFrameType::Flat, SuggestedFrameType::Light])
    );
    assert_eq!(suggestion.confidence, Confidence::Low);
}

#[test]
fn low_level_at_the_camera_minimum_is_a_medium_confidence_bias() {
    let suggestion = suggested(raw(0.002 * 65535.0, Some(0.0)));
    assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Bias));
    assert_eq!(suggestion.confidence, Confidence::Medium);
    assert!(!suggestion.preselect());
}

#[test]
fn a_known_camera_minimum_sets_the_bias_exposure() {
    let mut measured = raw(0.002 * 65535.0, Some(0.032));
    measured.camera_min_exposure_s = Some(0.032);
    assert_eq!(suggested(measured).verdict, Verdict::Type(SuggestedFrameType::Bias));
    measured.exposure_s = Some(1.0);
    assert_ne!(suggested(measured).verdict, Verdict::Type(SuggestedFrameType::Bias));
}

#[test]
fn low_level_at_a_long_exposure_is_low_confidence_light_or_dark() {
    for median in [0.0025, 0.009, 0.067, 0.19] {
        let suggestion = suggested(raw(median * 65535.0, Some(300.0)));
        assert_eq!(
            suggestion.verdict,
            Verdict::OneOf(vec![SuggestedFrameType::Light, SuggestedFrameType::Dark]),
            "median {median}"
        );
        assert_eq!(suggestion.confidence, Confidence::Low);
        assert!(!suggestion.preselect());
    }
}

#[test]
fn low_level_without_an_exposure_cannot_rule_out_bias() {
    let suggestion = suggested(raw(0.003 * 65535.0, None));
    assert_eq!(
        suggestion.verdict,
        Verdict::OneOf(vec![
            SuggestedFrameType::Light,
            SuggestedFrameType::Dark,
            SuggestedFrameType::Bias
        ])
    );
    assert_eq!(suggestion.confidence, Confidence::Low);
}

#[test]
fn normalized_data_is_a_master_and_skips_the_raw_rule() {
    // A master flat reads ~3.5% on the [0,1] scale: never a raw type.
    let suggestion = suggested(Measured {
        level: level(0.035, 0.9, None),
        exposure_s: Some(2.0),
        camera_min_exposure_s: None,
    });
    assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
    assert!(suggestion.median_fraction.is_none());
    assert_eq!(suggestion.candidates(), Vec::new());
    assert!(suggestion.reason.contains("[-0.5, 1.5]"), "{}", suggestion.reason);
}

#[test]
fn float_raw_data_is_read_against_a_16_bit_container() {
    let suggestion = suggested(Measured {
        level: level(33000.0, 40000.0, None),
        exposure_s: Some(1.0),
        camera_min_exposure_s: None,
    });
    assert_eq!(suggestion.verdict, Verdict::Type(SuggestedFrameType::Flat));
}

#[test]
fn dark_flat_is_never_suggested() {
    for median in [0.0, 0.001, 0.01, 0.1, 0.25, 0.4, 0.6, 1.0] {
        for exposure in [None, Some(0.0), Some(0.5), Some(5.0), Some(600.0)] {
            let suggestion = suggested(raw(median * 65535.0, exposure));
            assert!(suggestion
                .candidates()
                .iter()
                .all(|kind| kind.frame_type() != FrameType::DarkFlat));
        }
    }
}

#[test]
fn accepting_records_heuristic_suggestion_provenance_and_confidence() {
    let flat = suggested(raw(0.5 * 65535.0, Some(1.0)));
    let accepted = flat.accept(SuggestedFrameType::Flat).unwrap();
    assert_eq!(accepted.frame_type, FrameType::Flat);
    assert_eq!(accepted.evidence_source, "heuristic_suggestion");
    assert!((accepted.confidence - 0.9).abs() < f64::EPSILON);
    assert!(flat.accept(SuggestedFrameType::Light).is_none());

    let either = suggested(raw(0.005 * 65535.0, Some(120.0)));
    let dark = either.accept(SuggestedFrameType::Dark).unwrap();
    assert_eq!(dark.frame_type, FrameType::Dark);
    assert!((dark.confidence - 0.3).abs() < f64::EPSILON);
}

#[test]
fn only_a_high_confidence_measurement_contradicts_a_recorded_type() {
    let flat = suggested(raw(0.5 * 65535.0, Some(1.0)));
    assert!(flat.contradicts(FrameType::Light));
    assert!(flat.contradicts(FrameType::Dark));
    assert!(!flat.contradicts(FrameType::Flat));
    // Medium and low confidence never flag: bias, light-or-dark, master.
    let bias = suggested(raw(0.002 * 65535.0, Some(0.0)));
    assert!(!bias.contradicts(FrameType::Light));
    let either = suggested(raw(0.005 * 65535.0, Some(120.0)));
    assert!(!either.contradicts(FrameType::Flat));
    let master = suggested(Measured {
        level: level(0.035, 0.9, None),
        exposure_s: Some(2.0),
        camera_min_exposure_s: None,
    });
    assert!(!master.contradicts(FrameType::Light));
}

mod pass {
    use super::super::*;
    use platevault_pixels::fixtures::{quantize, write_fits, FitsImage};
    use platevault_pixels::{SampleFormat, Scaling};

    fn write(dir: &Path, name: &str, level: f64) -> PathBuf {
        let scaling = Scaling { zero: 32768.0, scale: 1.0 };
        let samples = quantize(&vec![level; 400 * 300], SampleFormat::I16, scaling);
        let bytes = write_fits(&FitsImage {
            width: 400,
            height: 300,
            channels: 1,
            samples: &samples,
            scaling,
            blank: None,
            cards: &[],
        })
        .unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn request() -> DeepClassifyRequest {
        DeepClassifyRequest {
            session_id: "session-1".into(),
            grid: SampleGrid::DEFAULT,
            camera_min_exposure_s: None,
        }
    }

    #[test]
    fn the_pass_suggests_each_measurable_frame_and_reports_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let flat = write(dir.path(), "a.fits", 33000.0);
        let light = write(dir.path(), "b.fit", 400.0);
        let broken = dir.path().join("c.fits");
        std::fs::write(&broken, b"not a fits file").unwrap();
        let raw = dir.path().join("d.cr3");
        std::fs::write(&raw, b"raw").unwrap();
        let frames = [
            FrameToMeasure { path: flat, exposure_s: Some(1.5) },
            FrameToMeasure { path: light, exposure_s: Some(300.0) },
            FrameToMeasure { path: broken, exposure_s: Some(1.0) },
            FrameToMeasure { path: raw, exposure_s: Some(1.0) },
            FrameToMeasure { path: dir.path().join("missing.fits"), exposure_s: None },
        ];
        let report = deep_classify(&request(), &frames, &AtomicBool::new(false));
        assert_eq!(report.session_id, "session-1");
        let outcomes = report.outcomes;
        assert_eq!(outcomes.len(), 5);
        let FrameOutcome::Suggested(first) = &outcomes[0] else { panic!("{outcomes:?}") };
        assert_eq!(first.verdict, Verdict::Type(SuggestedFrameType::Flat));
        let FrameOutcome::Suggested(second) = &outcomes[1] else { panic!("{outcomes:?}") };
        assert_eq!(second.confidence, Confidence::Low);
        for outcome in &outcomes[2..] {
            assert!(matches!(outcome, FrameOutcome::CouldNotMeasure(_)), "{outcome:?}");
        }
    }

    #[test]
    fn a_negative_full_scale_frame_gets_no_preferred_type() {
        let dir = tempfile::tempdir().unwrap();
        let scaling = Scaling { zero: -32768.0, scale: 1.0 };
        let samples = quantize(&vec![-500.0; 400 * 300], SampleFormat::I16, scaling);
        let bytes = write_fits(&FitsImage {
            width: 400,
            height: 300,
            channels: 1,
            samples: &samples,
            scaling,
            blank: None,
            cards: &[],
        })
        .unwrap();
        let path = dir.path().join("signed.fits");
        std::fs::write(&path, bytes).unwrap();
        let frames = [FrameToMeasure { path, exposure_s: Some(1.0) }];
        let report = deep_classify(&request(), &frames, &AtomicBool::new(false));
        let FrameOutcome::Suggested(suggestion) = &report.outcomes[0] else {
            panic!("{:?}", report.outcomes)
        };
        assert_eq!(suggestion.candidates().len(), 4);
        assert!(!suggestion.preselect());
    }

    #[test]
    fn integer_zeros_scaled_into_the_unit_range_are_a_master() {
        let dir = tempfile::tempdir().unwrap();
        let scaling = Scaling { zero: -32767.0, scale: 1.0 };
        let samples = quantize(&vec![0.0; 400 * 300], SampleFormat::I16, scaling);
        let bytes = write_fits(&FitsImage {
            width: 400,
            height: 300,
            channels: 1,
            samples: &samples,
            scaling,
            blank: None,
            cards: &[],
        })
        .unwrap();
        let path = dir.path().join("zeros.fits");
        std::fs::write(&path, bytes).unwrap();
        let frames = [FrameToMeasure { path, exposure_s: Some(1.0) }];
        let report = deep_classify(&request(), &frames, &AtomicBool::new(false));
        let FrameOutcome::Suggested(suggestion) = &report.outcomes[0] else {
            panic!("{:?}", report.outcomes)
        };
        assert_eq!(suggestion.verdict, Verdict::MasterOrProcessed);
    }

    #[test]
    fn one_bright_pixel_in_a_one_pixel_grid_is_no_suggestion() {
        // (412, 55) is where a 1x1 grid of 1-sample patches reads on a
        // 512x512 plane; every other pixel is NaN.
        let mut values = vec![f64::NAN; 512 * 512];
        values[55 * 512 + 412] = 65535.0;
        let samples = quantize(&values, SampleFormat::F64, Scaling::IDENTITY);
        let bytes = write_fits(&FitsImage {
            width: 512,
            height: 512,
            channels: 1,
            samples: &samples,
            scaling: Scaling::IDENTITY,
            blank: None,
            cards: &[],
        })
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one.fits");
        std::fs::write(&path, bytes).unwrap();
        let request = DeepClassifyRequest {
            grid: SampleGrid { patches_x: 1, patches_y: 1, patch: 1 },
            ..request()
        };
        let frames = [FrameToMeasure { path, exposure_s: Some(0.0) }];
        let report = deep_classify(&request, &frames, &AtomicBool::new(false));
        let FrameOutcome::CouldNotMeasure(reason) = &report.outcomes[0] else {
            panic!("{:?}", report.outcomes)
        };
        assert_ne!(reason, "");
    }

    #[test]
    fn a_canceled_pass_skips_the_frames_it_did_not_reach() {
        let dir = tempfile::tempdir().unwrap();
        let flat = write(dir.path(), "a.fits", 33000.0);
        let frames = [FrameToMeasure { path: flat, exposure_s: Some(1.0) }];
        let report = deep_classify(&request(), &frames, &AtomicBool::new(true));
        assert_eq!(report.outcomes, vec![FrameOutcome::Skipped]);
    }
}
