# Check a project's calibration

The **Calibrate** step of a project shows the flats, darks and bias each of its sessions gets. It is a check only: you change nothing here.

## Check a project's calibration before Apply

1. Select **Projects** in the source list.
2. Select the project.
3. Select **Calibrate**.
4. Look for **Sessions to fix before Apply**. If it is not there, no unsettled, changed or missing pins are listed here. Other blockers, such as an offline master, show on the Apply sheet.
5. If it is there, read each row. **Status** names the problem and **Session** names the session.

A row reads one of these:

- **Dark file changed**, **Flat file changed** or **Bias file changed**
- **Dark file missing**, **Flat file missing** or **Bias file missing**
- **Settle the calibration of** and the session name

![The Calibrate step with one session to fix and the Light sets diagram](images/12-project-calibration-check.png)

## Read the Light sets diagram

1. Open the project's **Calibrate** step.
2. Read **Light sets**. It shows one box for each group in the project.
3. In a group, each night folder has its own heading, such as **NIGHT_2026-10-12**, with its date.
4. Under each night, read one row for each session with lights in the next View. **Lights** shows the session and its frame count.
5. Read the **Flat**, **Dark** and **Bias** columns. Each shows a state. A pinned or suggested cell also shows its source and how far apart they lie.
6. To open a session, select its name in the **Lights** column.

A column's state reads one of these:

| State | Meaning |
|---|---|
| **Pinned automatically** | Matching picked it |
| **Pinned** | You picked it |
| **Suggested** | Needs confirming |
| **Waiting** | Nothing found yet |
| **No flats**, **No darks**, **No bias** | None chosen |
| **Drifted** | The pinned file changed |
| **Not found** | The pinned file is gone |
| **Offline** | PlateVault could not read the pins |

A master reads as **Master** with its date and revision, such as **Master · 10 Oct 2026 (revision 2)**, or as **Master (revision 2)** without a date. A raw set reads as its session's name. Under the source, flats show **Same night** or a count of nights apart. Darks and bias show a count of days apart, such as **2 days apart**. Without a date, it reads **Date unknown**.

## Read the Calibration check table

1. Open the project's **Calibrate** step.
2. Read **Calibration check**. Each row is one source the next View gets.
3. Read **Kind**, **Source**, **Master version** and **Files in View** for each row.
4. If the table reads **No calibration files in the next View**, the next Apply places no calibration files.

## See mixed dark or bias versions

1. Open the project's **Calibrate** step.
2. Look for **Mixed dark versions** or **Mixed bias versions**. They show beside the group name in **Light sets** and above **Calibration check**.
3. Point at **Mixed dark versions**. A card lists each dark version and the sessions that use it.

The View puts each version in the night folder of the lights that use it.

## Open the session behind a calibration problem

1. Open the project's **Calibrate** step.
2. Under **Sessions to fix before Apply**, select the row. Or open the row's actions menu and select **Open session**.
3. On the session page, read **Calibration**. The row with the problem reads, for example, **Dark pinned · Dark file changed**.

## See the calibration a closed project used

1. Select **Projects** in the source list.
2. Select **State: Open**, then select **Closed** or **Archived**.
3. Select the project.
4. Select **Calibrate**.
5. Read **Calibration used at Close**. Each row names a **Session** and what it used under **Dark**, **Flat** and **Bias**.

A cell reads **Master** with its revision, such as **Master (revision 2)**, the name of a raw set's session, or **None: declined**.
