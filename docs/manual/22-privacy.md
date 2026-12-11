# Privacy and network use

This page lists what PlateVault sends over the internet and how to turn each part off or avoid it.

## See what PlateVault sends over the network

| Feature | Server | When | What PlateVault sends |
| --- | --- | --- | --- |
| Online Target lookup, CDS Sesame | `cds.unistra.fr` | Only while **Look up Targets online** is on | The Target name you typed |
| Online Target lookup, SIMBAD | `simbad.cds.unistra.fr` | Only while **Look up Targets online** is on | The Target name you typed |
| Site map | `tile.openstreetmap.org` | After you select **Show map** | Requests for the map tiles on screen |
| Place search | `nominatim.openstreetmap.org` | After you select **Search** under **Find a place** | The place text you typed and the app language |

Each request also carries your IP address. The map tiles show roughly where your site is when the form already has coordinates.

**Look up Targets online** is off until you turn it on. While it is on, PlateVault sends the name from:

- **Search online** on the **Targets** page.
- The **Subjects** search in **New Project…** and in **Subjects and rigs**, as you type.
- **Test** in **Settings** > **Target lookup**.

## Turn online Target lookup on or off

1. Open **Settings** > **Target lookup**.
2. Select **Edit…**.
3. Switch **Look up Targets online** on or off.
4. Select **Save**.

With it off, Target search uses only your saved Targets and the Targets that ship with PlateVault.

## Choose which service answers Target lookups

1. Open **Settings** > **Target lookup**.
2. Select **Edit…**.
3. Under **Provider**, choose **CDS Sesame** or **SIMBAD**.
4. Select **Save**.

## Check that a lookup sends nothing

1. Open **Settings** > **Target lookup**.
2. Under **Test**, type a name in **Name to look up**, for example NGC 7000.
3. Select **Test**.

While online lookup is off, the result reads **Online lookup is off · nothing sent**.

## Set a site's position without the map

1. Open **Settings** > **Observing sites**.
2. Select **Add site…**. To change a saved site, open its row's actions menu and select **Edit…**.
3. Type **Latitude (° N)** and **Longitude (° E)**.
4. Do not select **Show map** or **Search**.
5. Select **Add site** or **Save changes**.

The map stays hidden each time the form opens, until you select **Show map**.

## Read the installer's privacy notice on Windows

1. Run the Windows installer.
2. Read the **Privacy notice** page.
3. In the `.msi` installer, tick **I have read the privacy notice**.
4. Select **Next**.

If your computer has no Microsoft Edge WebView2, the installer downloads Microsoft's WebView2 installer and runs it.
