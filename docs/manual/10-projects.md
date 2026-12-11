# Create and organise projects

A project collects the sessions of its subjects and rigs, and tracks them against your goals.

## Create a project

1. Select **Projects** in the source list.
2. Select **New Project…**.
3. Type a **Name**.
4. Under **Subjects**, type a target name or number.
5. Select the target in the list.
6. Repeat for each subject. To remove a subject, open its actions menu.
7. Under **Rigs**, tick each rig whose sessions the project must suggest.
8. Optionally, under **Goals**, select **Add goal** and pick a channel, or **From template** and a template. Creating the project copies these goals to each subject.
9. Optionally, type **Notes**.
10. Select **Create Project**. The new project opens.

![New Project with a subject, a rig and goals from the HOO template](images/10-projects-new.png)

## Start a project from a target

1. Select **Targets** in the source list.
2. Open a target.
3. Select **New Project…**.
4. **New Project** opens with the target already under **Subjects**.
5. Finish the dialog as in [Create a project](#create-a-project).

## Set a project's goals

1. Open the project.
2. In **Goals**, select **Edit goals…**. The dialog shows a section for each subject.
3. Select **Add goal**.
4. Select a channel, such as **OIII**.
5. Under **Counts**, select **Time** or **Frames**.
6. Type the **Hours** or **Frames**.
7. To count only sharp frames, type a value in **FWHM ≤ ″**.
8. To remove a goal, select its remove button, such as **Remove OIII goal**.
9. Select **Save**.

## Copy goals from a goal template

1. In **New Project** or **Edit goals**, select **Add goal**.
2. Select **From template**.
3. Select a template, such as **HOO**. In **New Project**, it replaces the goals in the sheet.
4. In **Edit goals**, if the subject or panel already has goals, confirm with **Apply template**. The template replaces the goals it shares with that subject. If it has no goals, the template applies at once.
5. If you need other values, change them.
6. Select **Create Project** or **Save**.

Your own templates show as *name* **(yours)**. To add a template, go to **Settings** › **Goal templates** and select **New template…**. To change one of yours, open its row's actions menu there and select **Edit…**.

## See a project's groups

1. Open the project. The **Sessions** step opens.
2. Read **Groups**. Each row shows one group:
   - **Rig**
   - **Framing**
   - **Sessions**, the number of sessions it holds
   - **Folder**
3. Read **Sessions**. It lists each session under the group that holds it.

PlateVault puts sessions with the same rig and framing in one group. A rig gets a second group, such as *RedCat 51 · Framing 2*, for a second framing.

![A project's Sessions step with two groups](images/10-projects-groups.png)

## Rename a group

1. In **Groups**, open the group's actions menu.
2. Select **Rename…**.
3. Type the new **Name**.
4. Select **Rename**.

## Create a new group from sessions

1. In **Sessions**, tick the sessions. They must all use one rig.
2. Select **New group…**.
3. Type a **Name**.
4. Select **Create group** *name*.

## Split a group

1. In **Sessions**, tick the sessions to split off. They must all be in one group.
2. Select **Split group…**.
3. Optionally, type a **Name**. Leave it empty and PlateVault names the group.
4. Select **Split**.

## Move sessions to another group

1. In **Sessions**, tick the sessions.
2. Select **More**.
3. Select **Move to group**.
4. Select the group. The list shows only groups on the same rig.

## Mark a group as a mosaic panel

1. In **Groups**, open the group's actions menu.
2. Select **Mark as panel**. The group's **Framing** reads **Mosaic panel**, and the project becomes a mosaic.
3. To undo, open the menu again and select **Unmark panel…**.
4. Confirm with **Unmark panel**. This removes the panel's goals.

## Remove a group

1. In **Groups**, open the actions menu of a group that holds no sessions or goals.
2. Select **Remove group…**.
3. Confirm with **Remove group**.

## Edit a project's name and notes

1. Open the project.
2. Select **Project**.
3. Select **Edit…**.
4. Change the **Name** or **Notes**.
5. Select **Save**.

## Change a project's subjects and rigs

1. Open the project.
2. In **Subjects and rigs**, select **Edit…**.
3. Add or remove subjects, and tick or untick rigs.
4. Select **Save**.

This changes which sessions the project suggests. Sessions already in the project stay until you remove them.

## Duplicate a project

1. Open the project.
2. Select **Project**.
3. Select **Duplicate…**. In **Projects**, the row's actions menu has the same item.
4. If you need another name, change the **Name**. It starts as *name* **(copy)**.
5. Under **Sessions**, tick the sessions the copy must keep.
6. Use the switches to choose the parts the copy must keep:
   - **Goals**
   - **Notes**
   - **View settings**
7. Select **Duplicate**. The copy opens.

PlateVault copies no files.

## Find a project

1. Select **Projects** in the source list.
2. Type in **Search Projects**. It matches project names and subjects.
3. To see closed or archived projects, select **State: Open** and pick **All**, **Closed** or **Archived**.
4. Select a row to open the project.
