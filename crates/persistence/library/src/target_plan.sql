-- The saved plan (D-W151, PLAN-TGT-FR-18): a Target is planned or not,
-- whatever the night. One row holds the plan's revision; it keeps it after the
-- last Target leaves, so no revision is reused.
CREATE TABLE IF NOT EXISTS target_plan (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- The planned Targets in schedule order; never a column of `targets`.
CREATE TABLE IF NOT EXISTS target_plan_members (
    target_id TEXT PRIMARY KEY NOT NULL REFERENCES targets (id),
    position INTEGER NOT NULL UNIQUE CHECK (position >= 0)
) STRICT;
