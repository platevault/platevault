# Match calibration masters

When you import a light session, PlateVault looks for darks, flats and bias that match it. These tasks show each session's calibration status. They also set how close a match must be.

## Find sessions that need calibration

1. Select **Sessions** in the source list.
2. Select **Status**.
3. Select **Needs calibration**. The number beside it counts the sessions in that list.
4. If the list is empty, it reads **None need calibration**.

A session is in this list when a dark, flat or bias is still open, or when a pinned file changed or went missing.

## Check a session's calibration status

1. Select **Sessions** in the source list.
2. Select the session.
3. Read **Calibration**. It lists **Dark**, **Flat** and **Bias** in their own rows.
4. Each row reads one state, such as **Dark pinned**, **Flat suggested**, **Bias waiting** or **No Bias**.
5. When a pinned file changed or went missing, the row adds **Dark file changed** or **Dark file missing**.
6. If the page shows **Calibration matching still has to run for this session.**, the session waits for another matching run.

## See which masters a project uses

1. Select **Projects** in the source list.
2. Select the project.
3. Select **Calibrate**.
4. Read **Light sets**. It lists each session with lights in the next View. Beside each night's lights, it shows **Flat**, **Dark** and **Bias** in their own columns.
5. Each column shows its state, such as **Pinned automatically** or **Waiting**.
6. Below a pinned or suggested state, read the source. A master reads as **Master** with its date and revision, such as **Master · 10 Oct 2026 (revision 2)**, or as **Master (revision 2)** without a date. A raw set reads as its session's name.
7. Under the source, read how far it lies from the lights, such as **Same night**, **2 days apart** or **Date unknown**.
8. Read **Calibration check**. Each row names a **Kind**, its **Source**, the **Master version** and the **Files in View**.
9. If **Sessions to fix before Apply** shows, select a row to open that session.
10. If **Calibration check** shows **Mixed dark versions**, point at it to see each dark version and the sessions that use it.

![The Calibrate step with Light sets and Calibration check](images/09-calibration-library-calibrate.png)

## Tune master matching

1. Select **Settings** in the source list.
2. Select **Matching**.
3. Read the table. It groups the values under **Framing**, **Flats**, **Darks** and **Bias**.
4. Select **Edit…**.
5. For flats, set **Rotation fine up to**, **Rotation warns up to** and **Nights apart at most**.
6. For darks and bias, set **Days apart at most**. The one value serves both.
7. Set **Mark darks and bias old after**, in days.
8. Turn **Keep raw calibration frames** on or off.
9. Select **Save**.

These checks always read **Exact match**, and the dialog has no field for them:

- **Exposure**, for darks only
- **Gain**
- **Offset**
- **Binning**
- **Readout mode**
- **Set temperature**

![Settings, Matching, with the Matching thresholds table](images/09-calibration-library-matching.png)

## Set how frames split into sessions

1. Select **Settings** in the source list.
2. Select **Matching**.
3. Select **Edit…**.
4. Set **Centres apart at most**, **Rotation difference at most** and **Overlap at least**.
5. For mosaics, set **Mosaic panels overlap at least** and **Mosaic panels overlap at most**.
6. Select **Save**.

New values apply to frames you import next. Sessions you already have keep their split.

## Set Moon limits per filter

1. Select **Settings** in the source list.
2. Select **Matching**.
3. Select **Moon limits…**.
4. For each filter, set **Separation at full Moon** in degrees and **Width** in days.
5. Select **Save**.
