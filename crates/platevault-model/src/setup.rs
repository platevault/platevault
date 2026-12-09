// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! First-run setup state (spec 064 LIB-FR-01, LIB-FR-27; J18, J40 S1): has
//! this library been through setup? The shell's route guard sends a library
//! that never left setup to Setup, and never redirects one that did.
//!
//! A library leaves setup by finishing it (Open library or Index later) or by
//! Set up later, which can leave it with no location, so the presence of
//! locations cannot stand in for this state. It only moves forward: a finished
//! library stays finished whatever exit it takes again.

use serde::{Deserialize, Serialize};

/// Where a library stands with first-run setup.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SetupState {
    // Setup never ran to an exit: the shell opens Setup.
    NotStarted,
    // Setup was left by Open library or Index later.
    Finished,
    // Setup was left by Set up later.
    Deferred,
}

/// How the user left first-run setup.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SetupExit {
    // Open library or Index later.
    Finish,
    // Set up later.
    Defer,
}

/// What leaving setup recorded: the new state, and whether this was the
/// library's first exit from setup, which opens the orientation walk
/// (LIB-FR-27). Both come from the one write, so two exits never both count
/// as the first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SetupLeft {
    pub state: SetupState,
    pub first_exit: bool,
}

impl SetupState {
    /// The state after leaving setup by `exit` from this one. Finishing
    /// always finishes; Set up later defers a library that has not finished
    /// and leaves a finished one finished.
    #[must_use]
    pub const fn after(self, exit: SetupExit) -> Self {
        match (self, exit) {
            (_, SetupExit::Finish) | (Self::Finished, SetupExit::Defer) => Self::Finished,
            (Self::NotStarted | Self::Deferred, SetupExit::Defer) => Self::Deferred,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SetupExit, SetupState};

    #[test]
    fn each_exit_moves_the_state_forward_only() {
        use SetupExit::{Defer, Finish};
        use SetupState::{Deferred, Finished, NotStarted};
        assert_eq!(NotStarted.after(Finish), Finished);
        assert_eq!(NotStarted.after(Defer), Deferred);
        assert_eq!(Deferred.after(Finish), Finished);
        assert_eq!(Deferred.after(Defer), Deferred);
        assert_eq!(Finished.after(Defer), Finished, "Set up later never undoes a finished setup");
        assert_eq!(Finished.after(Finish), Finished);
    }

    #[test]
    fn the_wire_names_are_snake_case() {
        assert_eq!(serde_json::to_string(&SetupState::NotStarted).unwrap(), "\"not_started\"");
        assert_eq!(serde_json::to_string(&SetupExit::Defer).unwrap(), "\"defer\"");
    }
}
