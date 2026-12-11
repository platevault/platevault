# Keep your results

The Output step lists the files in a project's `Output/` folder: the images you keep from processing.

## See a project's results

1. In the source list, select **Projects**.
2. Select the project.
3. Select the **Output** step.
4. Read the **Output of {project}** table.
5. To show or hide the **Mosaic panel** column, select **Columns**.
6. To read the folder again, select **More**.
7. Select **Rescan**.

| Column | Shows |
|---|---|
| File | The path inside `Output/`, such as `final/NGC7000_HOO.tif` |
| Kind and channel | The kind of result and its channel, such as Linear integration · Ha |
| Mosaic panel | The panel group the file belongs to |
| Status | Settled, or The file is still being written while your tool saves it |
| Origin | Saved by a tool, or Copied and verified for a file you copied with Copy to Output |
| Size | The file size |

A file your tool saves into `Output/` appears in the table without a rescan. Keep any subfolders you like inside `Output/`.

![The Output step with four results listed](images/14-results-list.png)

## Set a result's kind and channel

1. On the **Output** step, select **Kind and channel…** in the file's row.
2. In **Set the Kind of {file}**, choose one kind:
   - **Final image**
   - **Linear integration**
   - **Channel product**
   - **Mosaic panel**
   - **Assembled mosaic**
   - **Other**
   - **Not set**
3. If you chose **Other**, type a name in **Name of the kind**.
4. In **Set the Channel of {file}**, choose one channel:
   - **L**
   - **R**
   - **G**
   - **B**
   - **Ha**
   - **SII**
   - **OIII**
   - **Other**
   - **Not set**
5. If you chose **Other**, type a name in **Name of the channel**.
6. Select **Save**.

## Copy a file into Output

1. On the **Output** step, select **Copy to Output…**.
2. Next to **File to copy**, select **Choose…** and pick the file, such as a stacked image in `Processing/`.
3. In **Name in Output**, keep the file name or type a new one. To put the copy in a subfolder, start the name with the folder, such as `final/masterLight_SII.xisf`. The line under the box shows the full path, such as `Output/masterLight_SII.xisf`.
4. Select **Copy to Output**.

PlateVault checks the copy against the original before it lists it. The original stays where it was. If `Output/` already has a file with that name, PlateVault copies nothing: type another name.

## Keep mosaic panel results

1. In your processing application, save each panel's result in `Output/Panels/<panel folder>/`. The folder is a file-safe form of the panel group's name: the group **Panel 1** uses `Output/Panels/Panel-1/`.
2. Save the assembled mosaic in `Output/` itself.
3. On the **Output** step, read the **Mosaic panel** column: each panel file shows its panel group, such as **Panel 1**.

PlateVault takes the panel from the folder only, not from the file name or header. A mosaic without an assembled image is not incomplete.
