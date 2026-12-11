# Uninstall PlateVault

Remove the app, and choose whether its own data goes too. Uninstalling does not touch your image folders.

## Uninstall on Windows with the setup installer

If you installed with `PlateVault_<version>_x64-setup.exe`, use these steps. That installer puts PlateVault in `%LOCALAPPDATA%\PlateVault`, for your account only.

1. Quit PlateVault.
2. Open Windows **Settings**.
3. Choose **Apps**.
4. Choose **Installed apps**.
5. Find **PlateVault** and choose **Uninstall**. Or run `uninstall.exe` in `%LOCALAPPDATA%\PlateVault`.
6. To remove your data as well, tick **Delete the application data**. To keep it, leave the box clear.
7. Finish the uninstaller.

That box removes both Windows folders listed in [Find your PlateVault data](#find-your-platevault-data).

## Uninstall on Windows with the MSI installer

If you installed with `PlateVault_<version>_x64_en-US.msi`, use these steps. That installer puts PlateVault in `C:\Program Files\PlateVault`, for all users. You need administrator rights to remove it.

1. Quit PlateVault.
2. Open Windows **Settings**.
3. Choose **Apps**.
4. Choose **Installed apps**.
5. Find **PlateVault** and choose **Uninstall**. From a terminal, this does the same:

   ```powershell
   msiexec /x PlateVault_<version>_x64_en-US.msi
   ```

The MSI uninstaller leaves your data in place. To remove it, follow [Remove your PlateVault data](#remove-your-platevault-data) for each user who ran PlateVault.

## Uninstall on macOS from the disk image

1. Quit PlateVault.
2. Open the **Applications** folder.
3. Drag **PlateVault** to the Bin.

Your data stays. To remove it, follow [Remove your PlateVault data](#remove-your-platevault-data).

## Uninstall on macOS with Homebrew

1. Quit PlateVault.
2. To remove the app and keep your data, run:

   ```sh
   brew uninstall --cask platevault
   ```

3. To remove the app and most of its data, run:

   ```sh
   brew uninstall --zap --cask platevault
   ```

4. After `--zap`, delete the log folder by hand: `~/Library/Logs/dev.astro-plan.astro-library-manager`.

## Uninstall the AppImage on Linux

1. Quit PlateVault.
2. Delete the `PlateVault_<version>_amd64.AppImage` file.
3. If you added it to your applications menu with a tool such as AppImageLauncher, remove it with that tool.

Your data stays. To remove it, follow [Remove your PlateVault data](#remove-your-platevault-data).

## Uninstall the .deb package on Linux

1. Quit PlateVault.
2. Run:

   ```sh
   sudo apt remove plate-vault
   ```

Your data stays in your home folder. To remove it, follow [Remove your PlateVault data](#remove-your-platevault-data).

## Uninstall the .rpm package on Linux

1. Quit PlateVault.
2. On Fedora and its relatives, run:

   ```sh
   sudo dnf remove plate-vault
   ```

   On openSUSE, run:

   ```sh
   sudo zypper remove plate-vault
   ```

Your data stays in your home folder. To remove it, follow [Remove your PlateVault data](#remove-your-platevault-data).

## Find your PlateVault data

1. In PlateVault, open **Settings**.
2. Choose **About**.
3. Under **Data**, read the folder next to **Stored in**.

That folder sits inside PlateVault's data folder. PlateVault names each of its folders after the app's identifier, `dev.astro-plan.astro-library-manager`.

| System | Folder | What it holds |
| --- | --- | --- |
| Windows | `%APPDATA%\dev.astro-plan.astro-library-manager` | Catalogue, target lookup cache, settings, window position |
| Windows | `%LOCALAPPDATA%\dev.astro-plan.astro-library-manager` | Logs and web view data |
| macOS | `~/Library/Application Support/dev.astro-plan.astro-library-manager` | Catalogue, target lookup cache, settings, window position |
| macOS | `~/Library/Logs/dev.astro-plan.astro-library-manager` | Logs |
| macOS | `~/Library/Caches/dev.astro-plan.astro-library-manager`, `~/Library/WebKit/dev.astro-plan.astro-library-manager`, `~/Library/HTTPStorages/dev.astro-plan.astro-library-manager` | Web view data |
| macOS | `~/Library/Preferences/dev.astro-plan.astro-library-manager.plist`, `~/Library/Saved Application State/dev.astro-plan.astro-library-manager.savedState` | macOS app preferences and saved window state |
| Linux | `~/.local/share/dev.astro-plan.astro-library-manager`, or the same name under `$XDG_DATA_HOME` | Catalogue, target lookup cache, logs, web view data |
| Linux | `~/.config/dev.astro-plan.astro-library-manager` | Settings, window position |
| Linux | `~/.cache/dev.astro-plan.astro-library-manager` | Web view cache |

Some folders appear only after you use the feature that writes them.

If PlateVault was started with the `PV_LIBRARY_DATA_DIR` environment variable set, its catalogue and settings are in that folder instead, and **Stored in** shows it.

## Remove your PlateVault data

Removing this data deletes your catalogue and everything in it, such as projects and plans. You cannot undo it.

1. In PlateVault, open **Settings** > **About** and note the folder next to **Stored in**. That folder holds the catalogue you are about to delete.
2. Quit PlateVault, or uninstall it.
3. If you did not set `PV_LIBRARY_DATA_DIR`, or it was empty, delete each folder for your system from the table in [Find your PlateVault data](#find-your-platevault-data). Otherwise skip this step and follow step 4 only.
4. If you set `PV_LIBRARY_DATA_DIR` to a non-empty value, **Stored in** is your own folder. Do not delete it. It may hold other files. In that folder, delete only these files:
   - `catalog.sqlite`
   - `catalog.sqlite-wal`
   - `catalog.sqlite-shm`
   - `catalog.sqlite.owner`
   - `preferences.json`

   Some of these files may not exist. Leave the folder, its other files, and the default catalogue alone.
5. On Windows with the MSI installer, do this for each user who ran PlateVault.

## Keep your library when you uninstall

1. Uninstall PlateVault with the steps for your system.
2. On Windows with the setup installer, leave **Delete the application data** clear.
3. On macOS with Homebrew, run `brew uninstall --cask platevault`, without `--zap`.
4. Leave the folders in [Find your PlateVault data](#find-your-platevault-data) in place.

When you install PlateVault again, it opens the same catalogue.
