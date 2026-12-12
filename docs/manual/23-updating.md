# Update PlateVault

PlateVault checks for a new release and offers it in a system notification. When notifications are off or show no buttons, a notice in the PlateVault window offers it instead, with the same buttons.

## Install an update now

1. Wait for the **Update available** notification, or the **Update … is available.** notice in the window. Both name the new version.
2. Click **Install now**. PlateVault downloads the update and checks its signature.
3. If macOS asks for an administrator's name and password, enter them. On Linux, a `.deb` or `.rpm` copy asks for your password.
4. On macOS and Linux, PlateVault restarts in the new version. On Windows, PlateVault closes while the installer runs.

## Install an update when you quit

1. In the notification or the notice, click **Install on quit**. PlateVault downloads the update and checks its signature now.
2. When you are done, choose **Quit PlateVault** from the app menu, or close the main window.
3. PlateVault installs the update, then closes. Installing can take up to 5 minutes.
4. Open PlateVault. It runs the new version.

These quits close PlateVault without installing the update:

- the Dock's Quit
- signing out or shutting down
- a force quit or a crash

The next start shows the update again.

## Recover when an update fails at quit

1. Read the **Update not installed** notification. It names the reason.
2. If it says the PlateVault app was moved or replaced after it was opened, restart PlateVault, then install the update again. A path in this message is where PlateVault saved what it found in its place.
3. If it reads **couldn't be put back**, PlateVault saved your earlier copy at the path it names. Open that copy.
4. For any other reason, PlateVault keeps the version you have. Open PlateVault, and the next start shows the update again.
5. If the **Update installed** notification names a path, PlateVault found another app in its place. PlateVault keeps that app at the path shown.

A copy of PlateVault built outside a release package cannot update itself.

## Update the Homebrew cask

1. Open Terminal.
2. Run `brew upgrade --cask --greedy platevault`.

The cask says the app updates itself, so a plain `brew upgrade` skips it.

## Update a Linux package by hand

1. Download the new `.deb`, `.rpm` or `.AppImage` from the [latest release](https://github.com/platevault/platevault/releases/latest).
2. For a `.deb`, run `sudo apt install ./PlateVault_<version>_amd64.deb`.
3. For a `.rpm`, run `sudo dnf install ./PlateVault-<version>-1.x86_64.rpm`.
4. For an AppImage, replace the old file with the new one.
