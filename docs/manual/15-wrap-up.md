# Wrap up and close a project

Wrap up clears out a finished project's working files, archives its sessions and closes it.

## Open the wrap-up dialog

1. Open the project.
2. Select **Project**.
3. Select **Wrap up…**.

The **Wrap up** dialog opens at the first step you have not done yet: **Clean up**, **Move to Trash** or **Finish**. The strip at the top marks each step done or skipped.

If the project has changes that are not applied, PlateVault blocks **Proceed** and names how many. Select **Apply or discard changes** to go to the **View** step. After you apply or discard them, open **Wrap up…** again.

## Clean up the View

1. Open **Wrap up** at the **Clean up** step.
2. Under **Clean up the View**, tick the entries to remove. Copies start ticked, links and files in **In View (previous)** start unticked.
3. Check **Other Projects** and **Retained original** for each entry.
4. Select **Proceed**.

PlateVault deletes a link and moves a copy to the Trash. A file PlateVault cannot remove safely stays. The project page lists it under **… items stayed in place**, with the reason.

To skip this step, untick every entry and select **Proceed**.

## Move rejected frames, Processing files and duplicates to Trash

1. Open **Wrap up** at the **Move to Trash** step.
2. Tick the groups to remove: **Unusable frames**, **Processing files** or **Duplicates**.
3. Under **Changes**, check the files in each group.
4. Select **Proceed**.

Each group moves to the Trash whole or not at all. The message reads **Moved … files to the Trash · … stayed**. The project page lists the files that stayed, with the reason.

A master in **Processing** stays. Add it to the calibration library first.

To skip this step, untick every group and select **Proceed**.

## Archive the project and close it

1. Open **Wrap up** at the **Finish** step.
2. Under **Finish**, select **Archive**.
3. In **Destination**, keep the location marked **Default** or choose another.
4. Check **Volume identity**, **Free space** and **Writable**.
5. Under **Choose the sessions to archive**, tick the sessions to move.
6. Under **Changes**, check the **From** and **To** path of each file.
7. Select **Archive and close**.

PlateVault copies each file to the destination and checks the copy. It then moves the original to the Trash. A session another open project uses stays where it is.

![The Finish step with Archive selected and the Default destination](images/15-wrap-up-archive.png)

## Close a project without archiving

1. Open **Wrap up** at the **Finish** step.
2. Under **Finish**, select **Close without archive**.
3. Select **Close project**.

Every file stays where it is. A closed project has no **Wrap up…** item.

## Go back to an earlier step

1. In **Wrap up**, select **Back** to run the step before again.
2. Or select a done step in the strip, then select **Reopen step**.

Reopening a step also clears every step after it.

## Stop or resume an archive

1. While the archive runs, the project page shows **Closing the Project and archiving its sessions** with a file count.
2. To halt it, select **Stop archiving**.

The project reads **Closing**. PlateVault resumes the archive when it next starts. When the archive ends, the page shows **Archive finished**, or **The archive stopped before it finished** with each file's state.

## Set the default archive

1. Go to **Settings** › **Locations**.
2. In **Registered folders**, open the actions for a Captures location.
3. Select **Make default**.

**Default archive** shows the chosen location. The **Finish** step offers it first. Changing it moves no file.
