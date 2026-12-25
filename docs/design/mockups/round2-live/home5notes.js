/* Round-2 mock, Home alternatives: per-layout descriptions .
   Plain data, no imports, so the compare page and the report script read the same text. */
export const ALTS = {
  alt1: {
    name: 'By pipeline stage',
    line: 'One list in pipeline order (Import, Sort, Calibrate, Project). Open Projects are the last stage. Tonight is a slim rail.',
    drops: 'KPI strip, 5-week calendar, Library health bars, equipment D/F/B squares, Recent activity (all one click away).',
    regions: 'Pipeline (main), Tonight (rail).',
  },
  alt2: {
    name: 'By time',
    line: 'Tonight first, then the next 7 nights, then everything to do later. Order is the time you will act.',
    drops: 'KPI strip, open-Project goal bars (only a link), Library health bars, equipment squares, Recent activity.',
    regions: 'Tonight, Next 7 nights, To do.',
  },
  alt3: {
    name: 'By Project',
    line: 'The Project is the unit. Each open Project shows its goals, tonight window and next step. Chores that belong to no Project sit in one list below.',
    drops: 'KPI strip, 5-week calendar, Library health bars, equipment squares, Recent activity; Tonight shrinks to one strip.',
    regions: 'Tonight strip, Projects, Not in any Project.',
  },
  alt4: {
    name: 'By attention needed',
    line: 'Three buckets: Needs you (blocking or warning), Ready when you are (safe, one click), Tonight. No stages and no Projects on the page.',
    drops: 'KPI strip, calendar, Project goal bars, Library health bars, equipment squares, Recent activity.',
    regions: 'Needs you, Ready when you are, Tonight.',
  },
};
export const DENSE = 'Dense (a): header with 5 KPIs, Do next (5), Open projects (3 with goals), Recent activity (6), Tonight (4 with 5-week calendar), Library health (disks and equipment). Six regions, several repeated counts.';
