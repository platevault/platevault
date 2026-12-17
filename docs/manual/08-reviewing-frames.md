# Review frames

Frame review is the **Review** step of a session's intake.

## Look through a session's frames

1. Open a session from **Sessions**.
2. Select **Review frames**. The **Review** step opens with the frame list at the top and the current frame's preview under it.
3. Select a row to make it the current frame, or select **Previous frame** and **Next frame** in the toolbar.
4. To show only some frames, select **Quality** and choose **All**, **Picked**, **Rejected** or **Unreviewed**. **Picked**, **Rejected** and **Unreviewed** show their counts.
5. To see a frame's file, equipment and capture details, select **Show inspector**. Select **Close the inspector** to hide it.
6. To hide or show table columns, select **Columns**.

Under the preview, one plot per measurement shows its values across the session in **Capture order**. The current frame is the larger outlined dot, when it has a value for that measurement.

## Switch views and use the review keys

1. Select **Cycle view** to go through **Table**, **Filmstrip** and **Grid**. All three show the same frames, filter and selection.
2. Select **Cycle table height** to go through **About 8 rows**, **One-line strip** and **Full height**.
3. Select **Display** to set the view, the table height, the **Zoom** and the **Display stretch**.
4. To put two frames side by side, select **Compare**. Compare keeps the last reference if it still exists and is not the current frame. Otherwise it tries another selected frame, then the previous frame, then the next. To pick another, choose a frame under **Reference:**. Select **End compare** to stop.
5. To see the frame at full size, select **Fullscreen preview**. Press Esc to leave.

These keys work in every view:

| Key | Does |
|---|---|
| J or → | Next frame |
| K or ← | Previous frame |
| ↑ or ↓ | Previous or next row |
| P | **Mark Usable** |
| X | **Mark Unusable** |
| U | **Mark Unreviewed** |
| Shift+P, Shift+X | Mark, then go to the next frame |
| Space | Select or clear the current frame |
| Ctrl+A (⌘A on macOS) | **Select all shown frames** |
| Esc | Leave fullscreen, else clear the selection |
| Alt+1 to Alt+4 (⌥1 to ⌥4) | **All**, **Picked**, **Rejected**, **Unreviewed** |
| V | **Cycle view** |
| T | **Cycle table height**. From **Filmstrip** or **Grid**, it goes back to **Table** first |
| Z | **Zoom Fit or 1:1** |
| F | **Fullscreen preview** |
| C | **Compare frames** |
| I | **Show inspector** |
| Ctrl+I (⌘I) | **Corner inspector** |
| Ctrl+↩ (⌘↩) | **Finish review** |

The letter keys and Space need **Single-key shortcuts**, which is on by default. Turn it off or on in **Settings** › **Appearance**.

## Mark frames usable or unusable

1. Make a frame current.
2. Press P to mark it **Usable**, or X to mark it **Unusable**. Press U to set it back to **Unreviewed**. Or select **⋯** on its row and choose a mark.
3. The **Quality** column shows the mark as **Picked**, **Rejected** or **Unreviewed**.
4. To mark more than one frame, tick their rows or press Space on each. Then press P or X.
5. To mark all the frames you have not reviewed, select **Mark rest usable…**. Then confirm **Mark** *n* **frames Usable**.

![Review step with one frame Picked and one Rejected](images/08-reviewing-frames-mark.png)

After a mark on one frame, the next frame becomes current. To stop this, select **Display** and clear **Auto-advance after a mark**. A mark that takes the current frame out of the **Quality** filter always moves on. A mark on more than one frame keeps the current frame, unless the filter now hides it.

A mark on a selection made with Ctrl+A or **Select by threshold…** asks first.

## Select frames by a measurement threshold

1. Select **Select by threshold…** in the toolbar, or **Threshold…** beside a plot.
2. Under **Threshold metric**, choose a measurement, for example **FWHM**.
3. Under **Direction**, choose **above** or **below**.
4. For FWHM and HFR, choose the **Unit**: **Pixels** or **Arcseconds**.
5. Type the **Threshold value**. **Matches** shows how many frames it selects, and **Not measured** shows how many have no value.
6. Select **Select** *n* **frames**.
7. Press X to mark them **Unusable**, then confirm **Mark** *n* **frames Unusable**.

![Select by threshold dialog with FWHM above 3 px](images/08-reviewing-frames-threshold.png)

## Read star measurements

1. Select **Stars** in the toolbar. Rings show the measured stars on the preview.
2. Select **Show inspector**.
3. Select a ring on the preview, or select **Previous star** and **Next star** under **Stars** in the inspector.
4. Read the star's **Location**, **State** and fit values, for example **FWHM** and **HFR**.
5. Under **Cutouts**, compare the images of the star with its fit.

A star in the **Failed fit** or **Not fitted** state shows no widths, and **No fit because** gives the reason. **Warnings** lists the star's problems, for example a blend with a neighbouring star.

## Measure frames and read their state

1. Select **Measure frames** in the status line. It measures each frame that has no value yet, the current frame first.
2. To measure the selected frames first, select **Measure selected first**.
3. To stop, select **Cancel**. Frames already measured keep their values.

The **Measurement** column shows each frame's state:

| State | Means |
|---|---|
| **Measured** | The values are ready |
| **Verifying** | PlateVault shows the values and checks that the file did not change |
| **Measuring** | The frame waits in the queue, or PlateVault measures it now |
| **Not measured** | The frame has no value yet. Select **Measure frames** |
| **Failed** | PlateVault could not read the file. It measures it again only after the file changes |
| **Offline**, **Not found**, **Unreadable** | PlateVault cannot reach the file now |

To see the method and the time of a measurement, select **①** beside **Measured**.

## Finish the review

1. Mark every frame **Usable** or **Unusable**.
2. Select **Finish review**, or press Ctrl+↩ (⌘↩ on macOS). The next session in the **Needs review** queue opens at its **Review** step. When the queue is empty, **Sessions** opens.
