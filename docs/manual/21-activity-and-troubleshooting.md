# Check activity and fix problems

Activity lists the jobs PlateVault ran and how each one ended.

## Open the Activity page

1. Select **Activity** at the bottom of the source list.
2. Read the **Activity history** table. The newest job is at the top.

   | Column | Shows |
   |---|---|
   | **What** | The job, such as a scan or an archive |
   | **Outcome** | How the job ended, such as **Failed** |
   | **Detail** | For an archive or transfer, the files done, failed and skipped |
   | **When** | When the job started |
   | **Finished** | When the job ended |

3. If the table shows an error, select **Retry**.

The go-to keys G, then A, also open Activity.

![Activity with one failed scan and one interrupted archive](images/21-activity-and-troubleshooting-activity.png)

## Follow running work from the status bar

1. Find the running job in the middle of the status bar, such as **Scanning Captures**.
2. Select its name to open **Activity**.
3. To stop a scan, point at it and select **Cancel**. An archive has no **Cancel**.

## Open the page behind an error or warning

1. In the status bar, select the error or warning counter at the right.
2. In the menu, select a page, such as **Locations (1)**.

**Locations** opens with only the folders that need attention. To see every folder, select **Show all**.

## Scan a folder again after a failed scan

1. Go to **Settings** › **Locations**.
2. Open the row's actions (**⋯**) for the folder.
3. Select **Rescan**. If the folder's **State** is not **Online**, the item reads **Retry**.

## Reconnect an offline folder

1. Reconnect the drive or network volume.
2. Go to **Settings** › **Locations**.
3. Open the folder's actions (**⋯**).
4. Select **Retry**.
5. If the folder moved, select **Choose folder again…**. Then pick the folder.

See [Manage folders and drives](19-folders-and-drives.md) for the other folder states.

## Measure frames again after an interrupted run

1. Open the session in frame review.
2. Select **Measure frames**.

See [Measure frames and read their state](08-reviewing-frames.md#measure-frames-and-read-their-state).

## Finish an interrupted archive

The project's **Wrap up** can show that **The archive stopped before it finished: PlateVault resumes it at the next start**.

1. Quit PlateVault.
2. Open PlateVault again.
3. Check the archive's row in **Activity**.

## Save a change again

1. If a page shows **PlateVault couldn't save the change.**, select **Retry** next to it.

**Retry** runs the same change again.

## Fix an import or Apply message

| Message | Where to fix it |
|---|---|
| **File contents differ** | [Resolve a name clash](05-importing.md#resolve-a-name-clash) |
| **Waiting since … for a tool to release a file in …** | [Deal with a file in use or a failed Apply](13-view-and-apply.md#deal-with-a-file-in-use-or-a-failed-apply) |
| **Apply failed** | [Deal with a file in use or a failed Apply](13-view-and-apply.md#deal-with-a-file-in-use-or-a-failed-apply) |

## Gather details for a bug report

1. Go to **Settings** › **About**.
2. Copy the **Version** under **This build**.
3. Copy the folder under **Data** › **Stored in**.
4. Find the log files. PlateVault writes one file a day, named `plate-vault.log.` and the date:
   - Windows: `%LOCALAPPDATA%\dev.astro-plan.astro-library-manager\logs`
   - macOS: `~/Library/Logs/dev.astro-plan.astro-library-manager`
   - Linux: `~/.local/share/dev.astro-plan.astro-library-manager/logs`
5. Add your operating system, the steps that led to the problem, and the log file for that day.
