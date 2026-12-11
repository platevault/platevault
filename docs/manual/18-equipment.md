# Describe your equipment

Settings › Equipment holds your rigs, their filters and your cameras.

## Add a rig

1. In the source list, choose **Settings**, then **Equipment**.
2. Under **Rigs**, choose **Add rig…**.
3. Enter the **Rig name**.
4. Enter the **Camera** and pick the **Camera kind**: **Mono** or **OSC (colour)**.
5. Enter the **Telescope** and its **Focal length (mm)**.
6. Enter the **Pixel size (µm)**, **Sensor width (px)** and **Sensor height (px)**.
7. Choose **Save**.

Only the **Rig name** is required.

![The Add rig dialog with a camera, telescope and sensor filled in](images/18-equipment-add-rig.png)

## Change a rig

1. In the **Rigs** table, open **Actions for** the rig's name (the three-dot button).
2. Choose **Edit…**.
3. Change the fields.
4. Choose **Save**.

## Set a rig's filters

1. In the **Rigs** table, open **Actions for** the rig's name.
2. Choose **Edit filters…**.
3. To add a filter, choose **Add filter**.
4. For each filter, enter its **Name**.
5. Under **Matches FILTER**, enter the FITS FILTER values it matches, separated by commas, for example `OIII, O3`.
6. Under **Bands**, tick at least one band.
7. To take a filter off, choose **Remove filter** and its number, for example **Remove filter 2**.
8. Choose **Save**.

The **Filters** and **Bands** columns of the **Rigs** table show the result.

![The Filters dialog of a rig with two filters](images/18-equipment-filters.png)

## Add a camera

1. In Settings › Equipment, under **Cameras**, choose **Add camera…**.
2. Enter the **Camera** model.
3. Choose **Save**.

## Set a camera's alias and calibration defaults

1. In the **Cameras** table, open **Actions for** the camera's name.
2. Choose **Edit…**.
3. Enter a **Camera alias**. Two cameras of the same model each need their own alias.
4. If this camera's sessions need no darks or no bias, enable **Don't use darks** or **Don't use bias**.
5. Choose **Save**.

## Remove a rig or a camera

1. Open **Actions for** the row's name.
2. Choose **Remove…**.
3. In **Remove {name}?**, choose **Remove**.

You cannot remove a rig that a session, project or rig version still uses. You cannot remove a camera that a session, project or linked calibration master still uses.

## Add an unknown filter to its rig

A session's FITS FILTER value that no filter on its rig matches shows under the rig's name as **Unknown FILTER “{value}” · {n} sessions**.

1. On that notice, choose **Add filter…**.
2. In **Add {value}**, if the ticked **Bands** are wrong, change them.
3. Choose **Save**.

The new filter takes the value as its **Name** and matches it.

## Hide an unknown filter

1. On the **Unknown FILTER** notice, choose **Not now**.
2. The value moves to the rig's **Hidden** line.
3. To bring every hidden value of that rig back, choose **Show**.

Hiding a value does not change the rig's filters.
