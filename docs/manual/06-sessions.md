# Find and fix sessions

The Sessions page lists your light sessions, newest night first.

## Find a session

1. In the source list, click **Sessions**.
2. Type part of the session's name in **Search sessions**, for example `Ha` or `12 Oct`.
3. To show one header per night, click **Group: No grouping** and choose **By night**.
4. To show the **Provisional** column, click **Columns** and tick **Provisional**.
5. Click a column header to sort by it.

## Filter the list

1. On the Sessions page, click **Status**.
2. Choose one filter:
   - **Needs review**
   - **Needs a Target**
   - **Not in any Project**
   - **Needs calibration**
   - **Trashed**
3. To show only sessions with an open issue, click **Issues** and choose **With issues**.
4. To remove a filter, click its **×** in the row under the search box. To remove all filters, click **Clear filters**.

![The Sessions page with the Needs review filter on](images/06-sessions-filter.png)

## Open a session and read it

1. On the Sessions page, click a session. Or click **⋯** at the end of its row and choose **Open session**.
2. Under **Intake**, check the **Target**, the **Rig** and how many frames are still unreviewed.
3. Under **Calibration**, check the state of **Dark**, **Flat** and **Bias**.
4. Under **Frames**, check each frame's **Filter**, **Exposure**, **Quality** and **Availability**.
5. To set the target, click **Choose Target** or **Change Target**. To set the rig, click **Choose a rig** or **Change rig**.
6. To look through the frames, click **Review frames**.

![A session page with its Intake, Calibration and Frames sections](images/06-sessions-session-page.png)

## Correct wrong metadata

1. Open the session.
2. Click **Session**, then **Correct metadata…**.
3. In **Field**, choose the value to fix:
   - **OBJECT**
   - **Filter**
   - **Exposure**
   - **Gain**
   - **Offset**
   - **Set temperature**
   - **Focal length**
4. Type the right value. Leave it empty to clear the field.
5. Click **Preview**.
6. Under **Changes**, read the new value and the **Sessions after**.
7. To change the value, click the **Value** step, click **Edit value**, change the value and click **Preview** again.
8. Click **Apply correction**.

The correction applies to every frame of the session that is not in the OS Trash. Your files stay as they are. If the frames now form a different session, PlateVault opens that session.

## Add a session to a project

1. Open the session.
2. Click **Session**, then **Add to Project…**.
3. In **Projects**, choose an open project.
4. Read what the addition adds, for example the session's Target as a subject, or its rig.
5. Click **Add session**.

## Archive sessions

1. On the Sessions page, tick the sessions to archive. For one session, you can also click **⋯** at the end of its row.
2. Click **Archive…**.
3. In **Destination**, choose where the files go. PlateVault picks your default archive first.
4. Check that the list of sessions and the **Archive moves** are what you expect. A session that an open project uses stays where it is.
5. Click **Archive**.

If some files could not move, the Sessions page lists them and why.

## See trashed sessions

1. On the Sessions page, click **Status**.
2. Choose **Trashed**.

A trashed session's page shows **In the OS Trash**, and you cannot change it.
