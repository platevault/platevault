/* Iteration 3B entry. Loaded after app.js and screens2.js. It takes over the Home, Targets, Planner and Calibration routes
   by swapping the .app element app.js paints, so app.js, screens2.js and 3A's files stay untouched.
   Modules: sky3.js (sky model, invented data), core3.js (state, charts, popovers, wiring), home3.js, targets3.js, planner3.js, calib3.js. */
import { start } from './core3.js';
import './planner3.js';
import './targets3.js';
import './home3.js';
import './calib3.js';
start();
import './home5.js';
import './home6.js';
import './tgtbox.js';
import './projlist7.js';
import './shared-menu.js';
import './shared-target.js';
import './shared-filter.js';
import './targets9.js'; /* 9D1: Targets and Best nights (after planner3 / targets3, before start() runs the first paint) */
