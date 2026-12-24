# Copy rule: no descriptions

Owner rule, 2026-12-10: **a UI should not need a description; if it does, it is not a good UI.**

Spec: `specs/043-ui-redesign-platevault/spec.md` (section 3).

## Remove

- Helper text under a heading, field, switch or dialog.
- "What X does" and "what X never does" sentences.
- Reassurance: "Your library and its files are unchanged", "Nothing was written".
- Hints that restate the label, such as a search placeholder that lists the sources it searches.
- Notes that explain how a number is built or how a layout works.
- Startup stage names on the splash. Tour steps are exempt (see Exempt): each tour step explains its page.

## Keep

- Labels and values.
- Real errors: what failed and what to do.
- Empty states that state a fact ("No sessions yet.").
- A real consequence or warning, as a short fact: "Source files to Trash: 12", "Unsaved edits will be lost", "Re-add View in your tool".
- Confirm titles and the consequence a person must decide on, when it is not visible elsewhere.

## In code

- Do not pass `description`, `help` or `summary` to a field or section to explain it. Pass one only for a value or a state.
- Drop any `aria-describedby` that pointed at removed text.
- Delete the message key in every locale when its last use goes.
- `apps/desktop-ui/src/lib/copy-rule.test.tsx` lists the strings the owner named; none may return. Cut with the copy audit (batches B3, B4): "PlateVault retains last-observed metadata and decisions", "Light, dark or follow the system.", "The operation was cancelled.", "Rejection decisions stay yours", "Shown next to built-in FWHM", "the export fitted a circular PSF", "The profile may extend beyond the frame", and the other sentences in that list.
- Removed in the copy audit (batch B5): "Reopening this Project is off for now." A locked Project whose Reopen is off shows no Reopen item. Apply phases "Reserved" and "Manifest saved" show no line.
- Settings tips that restated their label, unit or default (field tips on Matching, Sites, Locations, Applications, Target lookup, Equipment cameras and Appearance, the Update restart summary, the Help threshold row, the About version reason) are deleted, not reworded. Their sentences are in the same test list.

## Exempt

Keep explanations only in teaching content the user chose to open: a help article, a guided tour step, or a component catalogue example. This exception covers the teaching text, not the whole page or a message prefix. On working pages, show labels, values, errors, empty-state facts and decision warnings. Do not add descriptions to headings, fields, switches or dialogs.
