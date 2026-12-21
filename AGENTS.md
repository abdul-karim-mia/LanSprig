# LanSprig development rules

- After each successful Windows release build, stop running LanSprig instances, reinstall using target/release/lansprig.exe --install, and verify the installed executable hash matches the release. Active shares are intentionally terminated during this update. Do not defer installation merely because a share is active.
