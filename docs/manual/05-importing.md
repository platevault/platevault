# Import captures

Import copies or moves frames from a card, drive or folder into your Captures and Calibration locations.

## Import from a card, drive or folder

1. Select **Import…** in the toolbar.
2. In the **Source** step, pick where the frames are:
   - For a card or USB drive, select **Use source** on its row under **Removable devices**.
   - For a saved source, select **Use source** on its row under **Saved sources**.
   - For another folder, select **Choose a folder…** under **Choose folder** and pick the folder.
3. Select **Preview**.
4. Read the counts under **Preview** and the **Into** path of each file.
5. Under **Copy or Move**, select **Copy** or **Move**.
6. Select **Import 4 frames**. The button shows how many frames are ready.
7. In the confirmation, select **Copy** or **Move**.

Lights go to a Captures location. Calibration frames and masters go to a Calibration location.

## Choose between copy and move

1. In the **Preview** step, go to **Copy or Move**.
2. To leave the source files where they are, select **Copy**.
3. To send each source file to the OS Trash after PlateVault checks its copy, select **Move**.
4. Select **Import 4 frames**. With **Move**, the confirmation shows how many source files go to the Trash.

If the source volume has no OS Trash, Move keeps the source file. That file then reads **Copied, source kept**.

## Preview where files go

1. Pick a source and select **Preview**.
2. Read the counts under **Preview**, for example **Ready**, **Duplicates** and **Held**.
3. Under **Import destinations**, check **Free space** and **Writable** for each location.
4. If a role has more than one location, select **Use location** on the location you want.
5. Under **Files**, read the **Into** column. It shows the folder for each file and names any tokens it left out. A dash means the file has no folder yet.
6. To give an **Unclassified** file a frame type, open its row actions, select **Type as**, then choose the frame type.
7. To skip a file, open its row actions and select **Leave out**.
8. To include a skipped file again, select **Take back in**.
9. To read the source again, select **Check again**.

![Import preview with the Files list and Copy or Move](images/05-importing-preview.png)

## Read the import summary

The **Import** step shows the result when the import ends.

1. Read **Status**, for example **Finished** or **Interrupted**.
2. Read the counts, for example **Imported**, **Duplicates** and **Failed**.
3. After a Move, read **Sources in the OS Trash** and **Sources kept**.
4. Under **Files**, read the **State** and **Reason** of each file you approved. The list leaves out duplicates.
5. Choose where to go next:
   - To open the Sessions list, select **Show in Sessions**.
   - To start your review, select **Review first session**. It opens the first session in the **Needs review** queue, or **Sessions** when the queue is empty.
   - To stay where you were, select **Close**.

An interrupted import offers **Retry** instead. See [Reconnect a source](#reconnect-a-source).

![Import summary after a Move](images/05-importing-summary.png)

## Save a source for next time

1. Select **Import…**.
2. Under **Choose folder**, select **Choose a folder…** and pick the folder.
3. Type a name in **Source name**.
4. Select **Save source**. The source appears under **Saved sources**.
5. Next time, select **Use source** on its row under **Saved sources**.
6. Select **Preview**.

The preview lists files that you already imported from a saved source as duplicates, and the import skips them. **Last import** shows the date of your last import from that source.

## Import from a removable device

1. Connect the card or drive.
2. Select **Import…**.
3. Find the device under **Removable devices**. It appears there after your computer mounts it.
4. Read **Reads as**. It names the capture software that made the folders, for example **ASIAIR** or **USB device**.
5. Read **Found**. It lists the markers that PlateVault matched, for example **Autorun folder**. Markers can be folders, files or file names.
6. Select **Use source** on its row.
7. Select **Preview**.

The device leaves the list when you remove it.

## Resolve a name clash

A file can go to a path where a different file with the same name already exists. PlateVault holds that file, and its **State** reads **File contents differ**. The existing file stays as it is.

To import the held file:

1. In the import, select **Cancel**.
2. Go to **Settings** > **Naming** and change the folder template. See [Change the folder names](#change-the-folder-names).
3. Select **Import…** and pick the same source.
4. Select **Preview**.

To skip the held file, open its row actions and select **Leave out**.

If the existing file has the same contents, the import skips the new file as a duplicate.

## Reconnect a source

- A saved source that your computer cannot reach reads **Offline**, **Not found** or **Unreadable** under **Saved sources**. Before you select **Preview**, connect the source.
- If the source goes away after the preview, the preview shows **Source disconnected** with its path. Before you import, connect the source and select **Check again**.
- If the source goes away during the import, **Status** reads **Interrupted**. Files that PlateVault already copied keep their state. Connect the source and select **Retry**.
- On Home, an interrupted import reads **Import stopped** under **Pending ingestions**. Select **Retry** on its row.

## Change the folder names

1. Go to **Settings** > **Naming**.
2. Under **Folder templates**, open the row actions for a frame type, for example **Lights**.
3. Select **Edit…**.
4. Change **Template**. **Preview** shows the folder for a sample frame. **Left out** names the tokens that have no value.
5. Select **Save**.

Templates set the folders. Files keep their own names.

The **Tokens** table lists the tokens that a template can use, for example `{target}`, `{filter}` and `{date}`. If a token has no value for a file, PlateVault leaves it out of the path.

To go back to the built-in template for one frame type, open its row actions and select **Use default**. To reset all templates, select **Restore defaults…**, then **Restore defaults**.

## Change the Group and Panel keywords

1. Go to **Settings** > **Naming**.
2. Under **Group keywords**, select **Edit…**.
3. Change **Group** or **Panel**. A keyword starts with a letter and holds only letters, digits and hyphens.
4. Select **Save**.
