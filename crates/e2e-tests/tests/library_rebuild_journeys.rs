//! Reserved test target for the rebuilt-frontend (apps/desktop-ui) real-UI journeys (astro-plan-sq6d7).
//!
//! Intentionally empty: the journeys land after the calibration surfaces and the
//! `window.__PV_E2E__` bridge in desktop-ui. The file exists now so
//! `.config/nextest.toml` can name the binary in its legacy-selection filter
//! (nextest rejects a filter naming a binary that does not exist). A selection run
//! with `--no-tests=fail` therefore fails until real journeys are added.
