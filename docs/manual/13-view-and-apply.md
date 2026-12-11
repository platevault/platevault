# Build the View and open it in your app

The View step builds a project's `View/` folder from its sessions and opens it in your processing application.

## Choose the application and input mode

1. Open the project and select **View**.
2. In **View settings**, select **Edit View settings…**.
3. In **Application**, choose a profile.
4. In **Input mode**, choose **Symlinks** or **Copies**.
5. Next to **Folder**, select **Choose…** and pick the folder that holds the project folder.
6. Select **Save**.

The new settings reach the `View/` folder at the next Apply.

![The View step with PixInsight chosen, before Apply](images/13-view-and-apply-view-step.png)

## Read the View folder layout

1. On the **View** step, select **Apply…**.
2. Under **The new View**, read the folder tree and the link or copy count of each folder.

The tree depends on the project. Examples:

- A night folder, such as `NIGHT_2026-10-12/`.
- A light folder, such as `Lights/Ha_300s/`, and a flat folder, such as `Flats/Ha/`, inside the night folder.
- `Darks/` and `Bias/` folders.
- A group folder per group when the project has two or more groups, such as `GROUP_<name>/`. A mosaic panel uses `PANEL_<name>/`. The project's group keywords can change both words.
- A second night folder for a second flat set, such as `NIGHT_2026-10-14-2/`.
- Light and flat folder names that also carry gain or offset, when the frames differ in them.

## Build the View

1. On the **View** step, select **Apply…**.
2. Check the facts at the top of the sheet:
   - **Input mode**
   - **Project folder**
   - **Entries**
   - **Footprint**
3. With **Copies**, also check **Peak space** and **Free space**.
4. Check the list under **Changes**.
5. Select **Apply**.

The **Apply** section shows **Applying the View**, then **View applied**. Select **Close** to clear it.

## Open the View in your application

1. On the **View** step, open **More** in **View settings**.
2. Select the item named for your application. For PixInsight, select **Open in PixInsight**.

PlateVault starts the application with its launch arguments, with `{view}` set to the project's `View/` folder.

To see the folder in your file manager, select **Reveal View** in the same menu.

![Open in PixInsight in the More menu](images/13-view-and-apply-open-in.png)

## Deal with a file in use or a failed Apply

1. If the **Apply** section shows **Waiting since … for a tool to release a file in …**, close that file in your application.
2. To stop the build, select **Cancel**. If the build stops in time, the section shows **Apply cancelled** and the old View stays. If the installation is under way, Apply finishes with the new View. Wait for the result before you use either View.
3. If the section shows **Apply failed**, read the reason and the files under **Files the build names**.
4. Fix the cause and select **Close**.
5. Select **Apply…** again.
6. If **Open in** shows **… didn't start. Check Settings › Applications.**, check the application's **Path** in **Settings** › **Applications**.

On Windows, the Apply sheet can show **Windows Developer Mode is off**. To go on, do one of these:

- Select **Open Windows settings** and turn Developer Mode on.
- When the notice offers it, select **Use copies**.

## Sort out View (previous)

1. On the **View** step, go to **View (previous)**.
2. Open the actions of a file.
3. Select **Keep**, **Move into View** or **Move to Trash…**.

A file marked **Keep** moves to `View (kept)/` at the next Apply.

## Add an application profile

1. Go to **Settings** › **Applications**.
2. Select **Add application…**.
3. In **Application**, choose the kind of application:
   - **PixInsight WBPP**
   - **Siril**
   - **SETI Astro Suite Pro**
   - **Other application**
4. Next to **Path**, select **Locate** and pick the application. **Name** fills in from it.
5. In **Launch arguments**, type the arguments. Use `{view}` for the View folder.
6. Select **Save**.

To add an application from **Detected**, open its actions and select **Add application…**.

To change a profile, open its actions in **Profiles** and select **Edit…**.

## Set the default View mode

1. Go to **Settings** › **Applications**.
2. Under **Project defaults**, set **Default View mode** to **Symlinks** or **Copies**.

The default applies to new projects only.
