# Installing Onyx

Onyx is signed with its own certificate, not an Apple Developer ID, so macOS asks you to approve the first open. You do this once. Updates after that install themselves with no warning.

1. Download `Onyx-<version>.dmg` from the [Releases page](https://github.com/AashrithKrishna/onyx/releases).
2. Open the DMG and drag **Onyx** onto **Applications**.
3. Open Onyx from Applications. macOS says it can't verify the app. Close that dialog.
4. Open **System Settings > Privacy & Security**, scroll down to the message about Onyx, and click **Open Anyway**. Confirm with your password or Touch ID.

(macOS 15 or later. Alternatively, in Terminal: `xattr -dr com.apple.quarantine /Applications/Onyx.app`, then open Onyx normally.)

Screenshots of these steps go in `docs/install/` (the owner adds them).

## Updates

Onyx checks for updates once a day, starting a few seconds after it opens. Choose **Onyx > Check for updates...** to check now, or turn off **Check for updates automatically** in Settings. Updates are signed; Onyx only installs ones signed with the project's update key.

## Where your data lives

`~/Library/Application Support/Onyx` holds your tabs, history and settings. Nothing is sent anywhere.

## Uninstalling

Quit Onyx, drag it from Applications to the Trash, and delete `~/Library/Application Support/Onyx` if you also want your data gone.
