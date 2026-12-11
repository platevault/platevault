# Install PlateVault

PlateVault runs on Windows (x64), macOS (Apple Silicon) and Linux (x64).

## Download PlateVault

1. Open the [latest release](https://github.com/platevault/platevault/releases/latest) on GitHub.
2. Under Assets, download the file for your computer. `<version>` is the release number, for example `0.6.1`.

| Computer | File |
| --- | --- |
| Windows x64 | `PlateVault_<version>_x64-setup.exe` or `PlateVault_<version>_x64_en-US.msi` |
| macOS, Apple Silicon | `PlateVault_<version>_aarch64.dmg` |
| Linux x64 | `PlateVault_<version>_amd64.AppImage`, `PlateVault_<version>_amd64.deb` or `PlateVault-<version>-1.x86_64.rpm` |

PlateVault has no build for Intel Macs, or for Windows and Linux on Arm.

## Install on Windows

1. Run `PlateVault_<version>_x64-setup.exe` or the `.msi` file.
2. If Windows shows "Windows protected your PC", click **More info**, then click **Run anyway**.
3. If the installer shows a Privacy notice, read it and click **Next**.
4. Follow the rest of the installer.
5. Open PlateVault from the Start menu.

If your computer has no Microsoft Edge WebView2, the installer downloads and runs Microsoft's WebView2 installer.

## Install on macOS

With the `.dmg` file:

1. [Verify the download](#verify-a-download) before you open it. Check the checksum of `PlateVault_<version>_aarch64.dmg` against the release's checksums. From `v0.7.0-rc.2` on, you can also check the attestation.
2. Open `PlateVault_<version>_aarch64.dmg`.
3. Drag PlateVault into the Applications folder.
4. Follow [Open PlateVault the first time on macOS](#open-platevault-the-first-time-on-macos).

With Homebrew:

1. Run:

   ```sh
   brew install --cask platevault/tap/platevault
   ```

2. Follow [Open PlateVault the first time on macOS](#open-platevault-the-first-time-on-macos).

## Open PlateVault the first time on macOS

Apple has not notarised PlateVault, so macOS stops it the first time. You approve it once.

On macOS 15 Sequoia and later:

1. Open PlateVault from the Applications folder. macOS says it cannot verify PlateVault. Click **Done**.
2. Open System Settings.
3. Open Privacy & Security.
4. Scroll down to Security. Find the message about PlateVault and click **Open Anyway**.
5. Enter your password, or use Touch ID.
6. Click **Open Anyway** again.

On macOS 14 Sonoma and earlier:

1. In the Applications folder, Control-click PlateVault and choose **Open**.
2. Click **Open** in the dialog.

If macOS says the app "is damaged", delete it, [verify a fresh download](#verify-a-download) and install that copy.

## Install on Linux

Use the file your distribution takes.

AppImage:

```sh
chmod +x PlateVault_*_amd64.AppImage
./PlateVault_*_amd64.AppImage
```

Debian, Ubuntu and their relatives:

```sh
sudo apt install ./PlateVault_*_amd64.deb
```

Fedora and its relatives:

```sh
sudo dnf install ./PlateVault-*-1.x86_64.rpm
```

openSUSE:

```sh
sudo zypper install ./PlateVault-*-1.x86_64.rpm
```

## Verify a download

To check the file's checksum:

1. Print the checksums of the release's files, with `v<version>` as the release tag:

   ```sh
   gh release view v<version> -R platevault/platevault --json assets --jq '.assets[] | [.name, .digest] | @tsv'
   ```

2. Print your file's checksum:
   - Linux: `sha256sum <file>`
   - macOS: `shasum -a 256 <file>`
   - Windows PowerShell: `Get-FileHash <file>`
3. Compare the two. The release lists each one as `sha256:` followed by the checksum.

Release v0.6.1 has no GitHub attestations, so use the checksum. Builds from `rc/v0.7.0-rc.2` publish an attestation for some files. To check which GitHub workflow built such a file, run this with the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify <file> -R platevault/platevault
```

This command needs an internet connection to GitHub.
