# Shared components, shell and step flow (apps/desktop-ui)

This page lists the shared components that `apps/desktop-ui` ships on `main`,
the regions of its app shell and the one step flow. It names each part by its
source path, so a reader can check the code. Paths are relative to
`apps/desktop-ui/src/`.

`apps/desktop-ui` is the clean rebuild (spec 063). The legacy frontend in
`apps/desktop/src/` is still on `main`, and `apps/desktop/src-tauri/tauri.conf.json`
still builds it. Spec 043 describes that legacy frontend. The wireframe export in
`docs/design/canvas-wireframes-2026-05-24/` names the mock's own parts, not the
app's.

The decisions behind this set are astro-plan-42eka (component set, page shell,
one step flow) and spec 063 FR-023 to FR-031 (`specs/063-clean-rebuild-contract/spec.md`).
The detail dock is spec 054 (`specs/054-adaptive-detail-dock/`).

## Layers

| Layer | Folder | What it holds |
| --- | --- | --- |
| L1 primitives | `components/ui/` | shadcn `base-nova` parts on `@base-ui/react` (`apps/desktop-ui/components.json`) |
| L2 composed | `components/app/` | actions, tables, fields, dialogs, feedback, status, step flow |
| L2 domain | `components/domain/` | astronomy and library views built from L1 and L2 |
| L3 templates | `components/templates/` | the window frame and the page templates |
| Shell | `app/` | the router root, source list, toolbar, status bar, palette and shortcuts |

`components/skin.css` holds the desktop skin of these parts. Its colours, radii
and spacing come from tokens in `themes.css`, built from `apps/desktop-ui/tokens/`.
A few sizes are literal, such as the 2 px focus outline (`components/skin.css:96`).

## App shell

`app/shell.tsx` wires the window. The look is in `components/templates/app-frame.tsx`.

| Region | Source | What it shows |
| --- | --- | --- |
| Root | `RootLayout` in `app/shell.tsx` | global shortcuts, `LiveAnnouncer`, `Toaster`, the routed page, `CommandPalette`, `ShortcutsDialog`, `NativeShellHost` (`api/native-shell-host.tsx`) and each contributed overlay (`app/contributions.ts`) |
| Window | `AppShell` and `AppWindow` in `app/shell.tsx`, `AppFrame` in `components/templates/app-frame.tsx` | `AppShell` is the app route's component (`routes.tsx:87`). It wraps the routed page in `AppWindow`, which renders `AppFrame`: the sidebar, toolbar, one scrolling `MainArea` and the status bar. Minimum window 1280 × 640 |
| Sidebar | `SidebarBody` in `components/templates/app-frame.tsx:135` | top to bottom: the brand row (app name and icon), the main `NavList`, then a footer area. That area holds any contributed `SidebarFooter` (`app/shell.tsx:227`), then the utilities `NavList` |
| Source list | `NavList` in `components/app/nav-list.tsx`, rows in `app/navigation.ts` | Home, Projects, Targets. Then the Library group with Sessions. Activity and Settings are the utilities rows. Sessions and Projects carry an issue `NavBadge`. Width 240 px, a 48 px icon rail when collapsed, a drawer (`Sheet`) below 768 px |
| Toolbar | rendered by `AppFrame` (`components/templates/app-frame.tsx:205`); `AppFrameToolbar` (line 60) is its slot type | the sidebar button, Back and Forward (`HistoryControl`, `app/history.tsx`), the palette field (`PaletteTrigger`, `components/app/palette.tsx`), Import… (`ToolbarImport`) and More ▾ (`MoreItems`: the app actions, then `ThemeMenuItems`) |
| Content | `MainArea` in `components/templates/app-frame.tsx` | the one scroll container, with a polite live region for route changes. Focus after a route change: see below the table |
| Status bar | `StatusBar` in `app/status-bar.tsx`, parts in `components/app/status-bar.tsx` | left: locations online and the selection count (`components/app/status-selection.ts`); middle: running scans with Cancel; right: issue counters, see below the table |
| Command palette | `CommandPalette` in `app/command-palette.tsx`, look in `components/app/palette.tsx` | ⌘K / Ctrl+K: destinations and app actions |
| Keyboard map | `app/shortcuts.tsx` | global keys, go-to keys from `app/navigation.ts`, `ShortcutsDialog` |
| Not found | `NotFoundPage` in `app/shell.tsx` | an `EmptyState` inside the window |
| Page error | `RouteErrorPage` in `app/shell.tsx` | an `EmptyState` with Retry inside the window |
| Window error | `ShellErrorPage` in `app/shell.tsx`, `SetupFrame` in `components/templates/app-frame.tsx` | an `EmptyState` with Reload in the bare frame |

Source list rows come from `app/navigation.ts`, which also declares Calibration.
A row shows only once its route is registered (`useRoutable`). On `main`,
`routes.tsx` registers no `/calibration` route, so that row stays hidden.

Focus after a route change (`useRouteFocus`, `app/shell.tsx:186`):

1. If the URL's hash names an element, that element takes focus, even when the
   old control is still on screen (`app/shell.tsx:198`, `moveFocus(true)`).
2. Otherwise a control that is still on screen keeps focus, such as a source
   list row.
3. Otherwise focus moves to the page `h1`, else `#main`.

Issue counters (`app/status-bar.tsx:280`): with no issues the bar shows a check
mark. A severity with zero issues shows nothing. A counter opens a menu of
affected pages, but only when one of those pages has a registered route.
Otherwise it shows its count as plain text.

`SetupFrame` is also the frame for first-run setup: a header and a centred
column, no source list, toolbar or status bar.

## Page templates

| Template | Source | Use |
| --- | --- | --- |
| `ListPage` | `components/templates/list-page.tsx` | one list: header bar, optional view tabs, one `DataTable` with its toolbar, the open row's `DetailPanel` docked beside it |
| `DetailPage` | `components/templates/detail-page.tsx` | one object: header bar, view tabs, a column of `Box` sections, an optional aside |
| `StepPage` | `components/templates/step-page.tsx` | the page host of a staged flow: strip, region and footer |
| `SettingsPage`, `ListSection` | `components/templates/settings-page.tsx` | one settings area |
| `Workspace` | `components/templates/workspace.tsx` | a full-height review surface (the session intake Review step) |
| `DetailDock`, `DetailPanel` | `components/templates/detail-panel.tsx` | the docked detail of a row or item (spec 054) |
| `useAdaptiveDock` | `components/templates/dock.ts` | where the dock sits: side from 1400 px, bottom below, or the user's pin; width presets |
| `ObjectMenu`, `ViewTabs`, `headerActions` | `components/templates/parts.tsx` | the object menu ("Project ▾"), view tabs and the header action rules |

Header rule shared by all templates: at most one primary and three standard
actions, and the object menu for the rest (`headerActions` in
`components/templates/parts.tsx`). No page description and no navigation buttons.

What else a header holds depends on the template:

| Template | Header content |
| --- | --- |
| `ListPage` | the title, and an optional count. A path only for a list inside an object, such as a Project's Trash |
| `DetailPage`, `StepPage` | the title. A path and a status (such as a `StatusBadge`) are optional: Home (`features/library/home-page.tsx:139`) and the setup Welcome step (`features/settings/setup-pages.tsx:135`) set neither |
| `SettingsPage` | an `h2` title, actions and a notice. No path or badge |

## Step flow

One renderer serves every staged flow. On `main` its callers are setup
(`features/settings/setup-pages.tsx`),
session intake (`features/library/session-intake.tsx`) and Wrap up
(`features/projects/wrap-up.tsx`). Calibration processes and runs do not use it
on `main` yet.

| Part | Source | Job |
| --- | --- | --- |
| `StepFlow`, `FlowStep` | `components/app/contracts.ts` | the flow as plain data: steps, the current step, `ordered`, `proceed`, `next`, `skip`, `reopen` |
| `StepStrip` | `components/app/step-flow.tsx` | under the page header, one glyph and word per step. With `onSelect` a step is a button. With `flow.linkFor` it is a link. Otherwise it is plain text |
| `StepFooter` | `components/app/step-flow.tsx` | one fixed bottom row. The step summary sits on the left. The current step gets Proceed. It also gets Skip only if it is optional, the flow has `skip` and Proceed is not null (`flowSkip`, line 107). An earlier step gets Reopen step if the flow has `reopen`. A locked step shows `Lock` and a `BlockersPreview` |
| `stepAccess`, `stepEditable` | `components/app/step-flow.tsx` | the order rule: `current`, `open`, `reopenable`, `locked`, `read-only` |
| `flowProceed`, `flowSkip`, `useFlowActions`, `useStepActions` | `components/app/step-flow.tsx` | the step's actions; an unmet gate keeps Proceed focusable but disabled with its `BlockersPreview` |
| `StepPage` | `components/templates/step-page.tsx` | hosts strip, region and footer; heights stay fixed so a step change moves nothing |
| `FormDialog` `steps` | `components/app/form-dialog.tsx` | the dialog host of a staged flow. Which step is in view is local state. On `main`: Import (`features/library/import-dialog.tsx:142`), whose progress is saved, so reopening it does not reset it to Source, and correct session metadata (`features/library/correct-metadata.tsx:114`). Same strip, but the buttons are in `DialogFooter` |

Step states (`FlowStep.state`): `todo`, `current`, `finished`, `skipped`,
`blocked`, `redo`. Proceed is the page's only primary. On the last step a flow
names its own action (FR-024: "Finish review", "Close project…"), per D-W76
and D-W77 in spec 063. A flow may set `proceed` to null on a step instead. Import
does this on its last step (`flow.proceed` in `features/library/import-dialog.tsx:114`). There is no
separate Mark done or Complete button.

## L1 primitives (`components/ui/`)

| File | Exports |
| --- | --- |
| `alert-dialog.tsx` | `AlertDialog`, `AlertDialogContent`, `AlertDialogHeader`, `AlertDialogTitle`, `AlertDialogDescription`, `AlertDialogTrigger` |
| `alert.tsx` | `Alert`, `AlertTitle`, `AlertDescription` |
| `badge.tsx` | `Badge`, `badgeVariants` |
| `breadcrumb.tsx` | `Breadcrumb`, `BreadcrumbList`, `BreadcrumbItem`, `BreadcrumbLink`, `BreadcrumbSeparator` |
| `button.tsx` | `Button`, `buttonVariants` |
| `checkbox.tsx` | `Checkbox` |
| `checkbox-group.tsx` | `CheckboxGroup` |
| `collapsible.tsx` | `Collapsible`, `CollapsibleTrigger`, `CollapsibleContent` |
| `combobox.tsx` | `Combobox`, `ComboboxInput`, `ComboboxContent`, `ComboboxList`, `ComboboxItem`, `ComboboxGroup`, `ComboboxLabel`, `ComboboxCollection`, `ComboboxEmpty` |
| `context-menu.tsx` | `ContextMenu`, `ContextMenuTrigger`, `ContextMenuContent`, `ContextMenuGroup`, `ContextMenuItem`, `ContextMenuLabel`, `ContextMenuSeparator`, `ContextMenuShortcut` |
| `dialog.tsx` | `Dialog`, `DialogTrigger`, `DialogContent`, `DialogHeader`, `DialogTitle`, `DialogDescription`, `DialogFooter`, `DialogClose`, `DIALOG_WIDTH` |
| `dropdown-menu.tsx` | `DropdownMenu`, `DropdownMenuTrigger`, `DropdownMenuContent`, `DropdownMenuGroup`, `DropdownMenuLabel`, `DropdownMenuItem`, `DropdownMenuCheckboxItem`, `DropdownMenuRadioGroup`, `DropdownMenuRadioItem`, `DropdownMenuSeparator`, `DropdownMenuShortcut`, `DropdownMenuSub`, `DropdownMenuSubTrigger`, `DropdownMenuSubContent` |
| `empty.tsx` | `Empty`, `EmptyHeader`, `EmptyMedia`, `EmptyDescription`, `EmptyContent` |
| `field.tsx` | `Field`, `FieldLabel`, `FieldError`, `FieldGroup` |
| `hover-card.tsx` | `HoverCard`, `HoverCardTrigger`, `HoverCardContent` |
| `info-tip.tsx` | `InfoTip` |
| `input.tsx` | `Input` |
| `input-group.tsx` | `InputGroup`, `InputGroupAddon`, `InputGroupButton`, `InputGroupInput` |
| `kbd.tsx` | `Kbd`, `KbdGroup` |
| `label.tsx` | `Label` |
| `lock.tsx` | `Lock` |
| `popover.tsx` | `Popover`, `PopoverTrigger`, `PopoverContent`, `PopoverTitle` |
| `progress.tsx` | `Progress`, `ProgressLabel`, `ProgressValue` |
| `radio-group.tsx` | `RadioGroup`, `RadioGroupItem` |
| `select.tsx` | `Select`, `SelectTrigger`, `SelectValue`, `SelectContent`, `SelectItem`, `SelectSeparator` |
| `separator.tsx` | `Separator` |
| `sheet.tsx` | `Sheet`, `SheetContent`, `SheetHeader`, `SheetTitle`, `SheetDescription` |
| `skeleton.tsx` | `Skeleton` |
| `slider.tsx` | `Slider` |
| `spinner.tsx` | `Spinner` |
| `switch.tsx` | `Switch` |
| `table.tsx` | `Table`, `TableHeader`, `TableBody`, `TableFooter`, `TableHead`, `TableRow`, `TableCell`, `TableCaption` |
| `tabs.tsx` | `Tabs`, `TabsList`, `TabsTrigger`, `TabsContent`, `tabsListVariants` |
| `textarea.tsx` | `Textarea` |
| `toast.tsx` | `Toaster`, `showToast` |
| `toggle.tsx` | `Toggle`, `toggleVariants` |
| `toggle-group.tsx` | `ToggleGroup`, `ToggleGroupItem` |
| `tooltip.tsx` | `Tooltip`, `TooltipTrigger`, `TooltipContent`, `TooltipProvider` |
| `use-close-unmount-fallback.ts` | `useCloseUnmountFallback` (a hook the popup parts share) |

## L2 composed (`components/app/`)

### Actions and menus

| Part | Source | Job |
| --- | --- | --- |
| `Action`, `MenuItem`, `PaletteCommand` | `components/app/contracts.ts` | one action descriptor for every surface; `kind` is primary, standard or destructive |
| `useAction`, `QuickActionModeProvider`, `ActionButton`, `ActionBar`, `ActionMenu`, `MenuItems`, `IconButton` | `components/app/actions.tsx` | header buttons (one primary, three standard, the rest in "More ▾"), named pull-downs ("Run ▾"), menu items with destructive last |
| `RowActions`, `RowContextMenu` | `components/app/row-actions.tsx` | the row ⋯ button and its right-click menu, one item list |
| `ActionToggle` | `components/app/action-toggle.tsx` | an on/off state a page header shows and changes |
| `DisplayMenu` | `components/app/display-menu.tsx` | "Display ▾": grouping, sort, columns |
| `useColumnChoice` | `components/app/column-choice.ts` | the Columns choice of a `DataTable`, kept per table |
| `CommandPalette`, `PaletteTrigger` | `components/app/palette.tsx` | the palette's look and its toolbar field |
| `NavList` | `components/app/nav-list.tsx` | the one source list, for the sidebar and the settings list |
| `CurrentLink`, `useFollowLink` | `components/app/links.tsx` | links shared by the shell, step pages and lists |

### Tables, filters and selection

| Part | Source | Job |
| --- | --- | --- |
| `DataTable`, `DataTableToolbar`, `sortRows` | `components/app/data-table.tsx` | dense table with sorting headers, a checkbox column, row actions, one-level expand and one Tab stop |
| Selection bar | `DataTable` `batchActions` in `components/app/data-table.tsx` | while rows are selected, the toolbar row reads "3 selected · 1 hidden by filters · actions · Clear selection" at the same height |
| `useStatusSelection` | `components/app/status-selection.ts` | a non-table list reports its selection count to the status bar |
| `FilterBar`, `FilterControls`, `useFacetChips` | `components/app/filter-bar.tsx` | one controlled filter row with facets and presets |
| `Box`, `BoxTable` | `components/app/box.tsx` | a hairline group panel and its table |
| `KeyValueList`, `Stat`, `PathText`, `DateText`, `FrameTotals`, `QualityBreakdown`, `ChannelCoverage`, `FilterChips` | `components/app/data.tsx` | data display |
| `EvidenceList` | `components/app/evidence-list.tsx` | the evidence behind an association, as a `DataTable` |

### Fields, pickers and dialogs

| Part | Source | Job |
| --- | --- | --- |
| `Field`, `TextField`, `TextAreaField`, `NumberField`, `SliderField`, `SelectField`, `ComboboxField`, `SegmentedField`, `SwitchField`, `ChoiceListField`, `PathField`, `FilesField`, `TokenTemplateField`, `TokenTable`, `ArgumentsField`, `FieldGroup` | `components/app/fields.tsx` | every field with a persistent label. Validation messages show under it through its own `FieldErrors` (`components/app/fields.tsx:86`). In a table cell (`hideLabel`) the label is visually hidden and no error line shows |
| `ClearableInput` | `components/app/clearable-input.tsx` | every text field that filters or searches |
| `FolderPicker` | `components/app/folder-picker.tsx` | the in-app folder chooser |
| `NightPicker`, `SitePicker`, `SiteLocationField`, `TargetPicker` | `components/app/pickers.tsx` | the night, site and target pickers |
| `ConfirmDialog`, `FileTable` | `components/app/confirm-dialog.tsx` | confirmation for irreversible or scope-changing actions, always an `AlertDialog`, with fold-out file detail |
| `DialogFooter`, `FormDialog`, `useDialogForm`, `useDialogCommit` | `components/app/form-dialog.tsx` | one footer order on every OS (Cancel, optional Skip, the action) and the dialog for tasks with fields |
| `SettingsSection`, `SettingsRow` | `components/app/settings.tsx` | a bordered list of rows with the label in a fixed column and help as visible text |
| `ThemePicker`, `ThemeSwatch`, `ThemeMenuItems` | `components/app/theme-picker.tsx` | the mode first, then the theme |

### Feedback, status and errors

| Part | Source | Job |
| --- | --- | --- |
| `EmptyState`, `Notice`, `NoticeSlot`, `ActionError`, `SaveState`, `UnknownValue`, `TableSkeleton`, `DetailSkeleton`, `LiveAnnouncer`, `announce`, `toast` | `components/app/feedback.tsx` | one route each. A disabled control shows a preview. A refusal sits beside its control. `ActionError` sits beside the control that failed. Field validation errors are the field's own (see Fields). A toast reports an off-screen effect, a page notice sits in the template slot |
| `Refusal`, `refusalFrom` | `components/app/refusal.tsx` | the terse "\<Action\> blocked · \<reason\> ▸" line beside the refused control |
| `Preview`, `BlockersPreview`, `BlockersBody`, `Blockable`, `UsedByPreview`, `MasterPreview`, `PlaceLink` | `components/app/previews.tsx` | hover-card previews, including the blockers of a disabled action |
| `StatusBadge`, `StatusBadges`, `statusMeta` | `components/app/status.tsx` | the shared status vocabulary; state is never colour alone |
| `Pill`, `CountBadge` | `components/app/pill.tsx` | inert tone-tinted tags and capped counts; a pill is never a control |
| `OperationPanel`, `OperationLine` | `components/app/operation-panel.tsx` | operation progress and outcome |
| `StatusBar`, `StatusGroup`, `StatusText`, `StatusSelection`, `StatusLink`, `StatusOperation`, `MiniProgress`, `StatusCounter`, `ListPopover`, `ListRows`, `ListOperationRow`, `ListNotice` | `components/app/status-bar.tsx` | the status bar's parts |
| `rowIssues`, `pageIssues`, `issuesFacet` | `components/app/issue-actions.ts` | Dismiss, Restore and Show dismissed on the rows and pages that own issues |
| `issueCopy`, `ISSUE_SEVERITY_ICON` | `components/app/issue-copy.ts` | an issue's glyph and terse words |
| `HelpTip`, `NoteRow`, `NoteMarker` | `components/app/tips.tsx` | help and note markers |
| `ChecklistRing` | `components/app/checklist.tsx` | a progress ring with its checklist |
| `CoachWalk` | `components/app/walk.tsx` | the onboarding walk |

### Page parts and support modules

| Part | Source | Job |
| --- | --- | --- |
| `PageHeader`, `Section`, `PageBody`, `ListDetail`, `useDocumentTitle` | `components/app/page.tsx` | page layout primitives the templates build on |
| `titleWhenCut` | `components/app/cut-title.ts` | the full text on hover for truncated text |
| `RunResult`, `settled`, `failureRoute` | `components/app/run-result.ts` | the result contract every action host shares |

## L2 domain (`components/domain/`)

| Part | Source |
| --- | --- |
| `CalibrationChoices`, `CalibrationChoiceBadge` | `components/domain/calibration-choices.tsx` |
| `CalibrationDiagram` | `components/domain/calibration-diagram.tsx` |
| calibration view model (`CalibrationChoice`, `MatchEvidence`) | `components/domain/calibration-model.ts` |
| `roundCoordinate`, `validLatLon` | `components/domain/coordinates.ts` |
| `CornerGrid` | `components/domain/corner-grid.tsx` |
| `CornerField` | `components/domain/corner-field.tsx` |
| `FieldMap` | `components/domain/field-map.tsx` |
| `DuplicatesBadge` | `components/domain/duplicates-badge.tsx` |
| `FrameThumbnails`, `FrameThumbnail` | `components/domain/frame-thumbnails.tsx` |
| `GoalKindsFields`, `GoalTemplateChoice`, `GoalValuesEditor` | `components/domain/goal-fields.tsx` |
| `GradeBadges`, `GradeBadge` | `components/domain/grade-badges.tsx` |
| `Histogram` | `components/domain/histogram.tsx` |
| `LocationFreeSpace` | `components/domain/location-space.tsx` |
| `MasterAgeBadge` | `components/domain/master-age-badge.tsx` |
| `MoonLimitsDialog` | `components/domain/moon-limits.tsx` |
| `MosaicField` | `components/domain/mosaic-field.tsx` |
| `NightCalendar`, `MoonPhase` | `components/domain/night-calendar.tsx` |
| `StageCell`, `GoalsCell`, `ProjectCell` | `components/domain/open-work-cells.tsx` |
| Open work derivations (`stageOf`, `summariseGoals`) | `components/domain/open-work.ts` |
| `PlanCriteriaDialog` | `components/domain/plan-criteria-dialog.tsx` |
| `PlanCriteriaFields` | `components/domain/plan-criteria-fields.tsx` |
| planning criteria (`criteriaOf`, `criteriaErrors`) | `components/domain/plan-criteria.ts` |
| `Plate` | `components/domain/plate.tsx` |
| `projectNextStep` | `components/domain/project-next-step.ts` |
| `ReadinessBadge` | `components/domain/readiness-badge.tsx` |
| `NoSavedRigs` | `components/domain/saved-rigs.tsx` |
| `sessionLabel`, `useSessionSummaries` | `components/domain/session-label.ts` |
| `SessionPlots` | `components/domain/session-plots.tsx` |
| `SiteMap` | `components/domain/site-map.tsx` |
| `MoonLine`, `DarkLine`, `SparkNight`, `SparkSky`, `AltitudeSpark` | `components/domain/sky-lines.tsx` |
| `StarCutouts` | `components/domain/star-cutouts.tsx` |
| `ViewFolderTree` | `components/domain/view-folder-tree.tsx` |
