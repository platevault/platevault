# Manage folders and drives

Settings › Locations lists the folders PlateVault reads and writes, and shows whether PlateVault can reach each one.

![Settings › Locations with one offline network folder](images/19-folders-and-drives-offline.png)

## Add a folder

1. In the source list, click **Settings**, then **Locations**.
2. Click **Add location…**.
3. In **Role**, choose the folder's role:
   - **Captures**
   - **Calibration**
   - **Results**
4. Click **Choose a folder** and pick the folder.
5. Check the **Display name**. PlateVault fills in the folder's name. To use another name, type it.
6. Click **Add location**.
7. Click **Actions for** the new folder's name at the end of its row and choose **Scan now**. Adding a folder does not read its files. The scan does.

## Rename a folder

1. On the Locations page, click **Actions for** the folder's name at the end of the folder's row.
2. Choose **Rename…**.
3. Type the new **Display name** and click **Save**.

## Choose the default archive folder

1. On the Locations page, click **Actions for** the folder's name at the end of a **Captures** folder's row.
2. Choose **Make default**.

The folder's name shows under **Default archive**. Archive steps offer this folder first. Changing it moves no file.

## Read a folder's state

The **State** column shows one of these. A **Retired** folder also keeps its row, with no actions.

| State | Meaning |
| --- | --- |
| **Online** | PlateVault can read the folder. |
| **Offline** | PlateVault cannot reach the folder or its drive, for example an unplugged disk or an unmounted share. |
| **Unreadable** | The folder is there, but PlateVault has no permission to read it. |
| **Unverified** | A folder is at the path, but PlateVault cannot confirm that it is the folder you added. |

To see why a folder is not **Online**, click **›** at the start of its row. **Access** names the failure and **Recorded** says when it happened.

An **Offline** folder keeps the frames and quality marks PlateVault last saw. Its **Used** and **Free** read **Unknown** until it is back.

A frame reads **Not found** only when a scan read its folder and did not find the file.

The status bar shows how many folders are online, for example **3 of 4 online**. Click it to open the Locations page.

## Reconnect an offline folder

1. Plug in the drive or mount the share.
2. On the Locations page, click **Actions for** the folder's name at the end of the folder's row.
3. Choose **Retry**. PlateVault scans the folder and checks it again.
4. If the same drive now has another path, choose **Choose folder again…** instead. Pick the folder at its new path.

**Choose folder again…** accepts only the same folder on the same volume. To move to another drive, use **Remap…** below.

## Move a folder to a new place

After you copy or move the files to another folder or drive, use these steps.

1. On the Locations page, click **Actions for** the folder's name at the end of the folder's row.
2. Choose **Remap…**. For an **Unverified** folder, choose **Re-point…**.
3. Pick the folder that now holds the files.
4. Read the review:
   - **From** and **To** show the old and new paths.
   - **Frames** counts the frames with the same bytes in the new folder.
   - **Files on disk** reads **No file changes**.
5. Click **Remap** with the frame count, for example **Remap 1 frame**.

If the new folder does not hold the same files, **Remap refused** shows how many frames failed each check.

## Grant access again

1. On the Locations page, click **Actions for** the folder's name at the end of an **Unreadable** folder's row.
2. Choose **Grant access…**.
3. Pick the same folder.

## Bring back a network folder

PlateVault does not mount network shares.

1. Mount the share in your operating system.
2. On the Locations page, click **Actions for** the folder's name at the end of the folder's row.
3. Choose **Retry**.

An unmounted share reads **Offline**, never **Not found**.

## Scan folders a scan missed

When a scan cannot read some folders, the row gets a **›** at its start.

1. Click **›** at the start of the row.
2. Under **Folders no scan has read since they failed**, find the folder.
3. Click **Scan** with the folder's path, for example **Scan /Volumes/Astro-T7/Captures/2026-10-12 again**.

Frames in a folder a scan could not read keep their last state.

## Read changes made outside PlateVault

1. On the Locations page, click **Actions for** the folder's name at the end of the folder's row.
2. Choose **Rescan**.

The **Scanned** column shows when the last scan finished.

## Set when free space counts as low

1. On the Locations page, under **Low space**, click **Edit…**.
2. In **Low space below (%)**, type a whole number from 1 to 50.
3. Click **Save**.

A folder whose drive has less free space than that share shows **Low space** in its **Free** column.
