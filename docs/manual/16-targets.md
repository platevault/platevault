# Browse and add targets

Targets lists the objects you image and the catalogues you can add them from, with sky values for one night at one site.

## Find a target and add it

1. In the source list, select **Targets**.
2. Type a name or catalogue ID in the **Name or catalogue ID** box. The list narrows as you type.
3. If nothing matches, select **Search online**. The results table opens under the title **Search results for** your text. Its **Source** column says where each result came from:
   - **My targets**
   - **Library**
   - **Bundled catalogue**
   - **SIMBAD** or **CDS Sesame**, the online lookup
4. Select a result. A target already in **My targets** opens. PlateVault adds any other result to **My targets** as a favourite, and a message names it, for example "M 33 added to favourites".

To pick from a catalogue instead:

1. Select the **Browse catalogues** tab.
2. Open **Catalogues** and tick one or more catalogues, for example **Messier** or **NGC**.
3. Select a row. The **In My targets** column shows a tick for targets you already have. Selecting any other row adds it to **My targets** as a favourite.

## Search by coordinates

1. On **Targets**, select **Search by coordinates**.
2. Enter **RA (°)** and **Dec (°)**. Decimal degrees work, and so do forms such as `00h42m44s` and `+41 16 9`.
3. To search a wider or narrower area, change **Radius (°)**. It starts at 1.
4. Select **Search**. The table lists up to 20 targets inside the radius, nearest first, with their **Separation**.
5. Select a row to open it or add it to **My targets**, as with any search result.
6. Select **Close** to go back to the list.

The coordinate search uses only the bundled catalogues and your saved targets. It does not use the online lookup.

## Switch the view, columns and presets

1. Select the **My targets** or **Browse catalogues** tab.
2. To show or hide a column, open **Columns** and tick or clear it.
3. To sort, select a column header, such as **Max alt** or **Img time**.
4. To apply a preset, open **Presets** and choose one, such as **Best tonight**. Its rule shows beside the **Targets** title.
5. To keep the current tab, catalogues, preset and sort as a preset:
   1. Open **Presets** and select **Save current…**.
   2. Enter a **Name** and select **Create preset**. The preset appears under **Saved**.
6. To rename a saved preset, apply it and select **Rename preset…**. Enter the new **Name** and select **Rename**.
7. To delete a saved preset, open **Presets**, point to **Delete** and choose the preset. Then select **Delete**.
8. To remove every filter, select **Clear filters**.

To plan a night for your targets, see [Plan observing nights](17-observing-plans.md).

![The Targets list with the Best tonight preset and a rig chosen](images/16-targets-list.png)

## Mark favourites and filter by them

1. On a row, open **Actions for** the target's name (the three-dot button) at the right.
2. Select **Add to favourites** or **Remove from favourites**.
3. To show only favourites, open **Favourite** and choose **Yes**. Choose **No** for the others, or **All** for every target.

On a target's own page, select the **Favourite** button beside its name to switch it on or off.

## Pick the rig the list plans for

1. On **Targets**, open the **Rig** button above the table. It reads **Rig: No rig selected** until you choose one.
2. Choose a rig, such as **RedCat 51**.
3. The list adds a **Fit** column that says how each target fits that rig's field.

The rigs come from [Describe your equipment](18-equipment.md).

## Open a target

1. On the **My targets** tab, select a row.
2. The target's page opens. It has these sections:

   | Section | What it shows |
   | --- | --- |
   | **Tonight** | The site and night, with **Max alt**, **Img time**, **Suitable filters**, **Lunar**, **Dark** and **Moon** |
   | **Window** | The chosen night and the six after it, each with its window or the reason there is no window |
   | **Goals** | What open projects still need for this target |
   | **Reminders** | **Enable notifications…** for this target |
   | **Identity** | **Designation**, **Aliases**, **Type**, **Coordinates** and **Angular size** |
   | **Library** | **Sessions**, time **Captured**, and captured, usable and unreviewed time per filter |
   | **Projects** | The open projects that have this target as a subject |
3. Select **Targets** at the top left to go back to the list.

![The M 31 target page](images/16-targets-page.png)

## Add a target to a project

To add this target's sessions to a project you already have:

1. Open the target's page.
2. Select **Add to Project…**.
3. Choose the project in **Projects**.
4. Under **Sessions**, tick the sessions to add. **Select All** ticks every available session. Sessions marked **Offline** stay unticked.
5. If **Adds** shows, read it to see what the project gains. Select **Add session**. With more than one session ticked, the button reads, for example, **Add 2 sessions**.

To start a new project for this target:

1. Open the target's page.
2. Select **New Project…**. The **New Project** dialog opens on **Projects** with the target under **Subjects**.
3. Fill in the rest as in [Projects](04-projects.md#creating-a-project), then select **Create Project**.
