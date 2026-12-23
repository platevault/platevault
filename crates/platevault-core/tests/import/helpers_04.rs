// ── #2407 r13: a user's decision is in the one sequence space ──
/// The decision the user makes on the flat in a decided schedule, and what
/// the flat reads once it is the target.
#[cfg(unix)]
async fn user_decides(library: &Library, pair: Pair, f1: Option<InputRef>) -> Result<(), String> {
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = sessions.first().ok_or("a light session")?.session.id;
    let status =
        library.catalog().session_calibration(session, InventoryProbe::default()).await.unwrap();
    let generation = status.calibration.generation;
    let done = match (pair, f1) {
        (Pair::NoLater, Some(input)) => library
            .reassign_calibration(session, InputKind::Flat, input, generation, None)
            .await
            .map(drop),
        _ => library
            .catalog()
            .decline_calibration(&[(session, generation)], InputKind::Flat)
            .await
            .map(drop),
    };
    done.map_err(|error| format!("Decide: {error}"))
}

#[cfg(unix)]
fn user_implied(pair: Pair, flat: &PinState) -> bool {
    match pair {
        Pair::NoLater => matches!(flat, PinState::Pinned { origin: PinOrigin::Reassigned, .. }),
        Pair::NoAccept | Pair::LaterAccept => {
            matches!(flat, PinState::Declined { origin: DeclineOrigin::User })
        }
    }
}

/// Two answered imports and the user's own decision on the session, made
/// once either import has run: the decision is the newest entry, so every
/// order of the steps ends at it.
#[cfg(unix)]
async fn run_decided(pair: Pair, schedule: Vec<RaceStep>) -> Result<(), String> {
    let (fixture, answered, f1) = Box::pin(answer_both(pair)).await;
    let library = Arc::clone(&fixture.library);
    let mut ids = [answered[0].id, answered[1].id];
    for step in &schedule {
        match step {
            // `Retry` stands for the user's decision here.
            RaceStep::Retry => user_decides(&library, pair, f1).await?,
            _ => Box::pin(take_step(&fixture, &answered, &mut ids, *step)).await?,
        }
    }
    let flat_now = light_flat(&library).await;
    if !user_implied(pair, &flat_now) {
        return Err(format!("the user's decision is the target, the flat reads {flat_now:?}"));
    }
    Ok(())
}

/// A solver that answers one fixed angle and counts its calls.
struct FixedAngle {
    angle: f64,
    calls: std::sync::atomic::AtomicUsize,
}

impl platevault_core::solver::Solver for FixedAngle {
    fn solve(
        &self,
        request: &platevault_core::solver::SolveRequest,
    ) -> Result<platevault_core::solver::SolveSolution, platevault_core::solver::SolveError> {
        use platevault_core::solver::{Parity, SolveSolution};
        self.calls.fetch_add(1, Ordering::Relaxed);
        request.validate()?;
        Ok(SolveSolution {
            ra_deg: 0.0,
            dec_deg: 0.0,
            pixel_scale_arcsec_per_px: 1.0,
            rotation_deg: self.angle,
            parity: Parity::Normal,
            field_size_deg: None,
            solver_id: "fixed".into(),
            match_count: Some(30),
            confidence: Some(1.0),
        })
    }
}
