# Rewind

Rewind keeps the last moments of your game in memory and saves them as a clip when you press a hotkey. It records on your graphics card, so games keep their frame rate. It is free, open source and works offline.

## Requirements

- Windows 11
- An NVIDIA (RTX 20 series or newer) or AMD (RX 5000 series or newer) graphics card

## Install

1. Download `Rewind.App-win-Setup.exe` from the [latest release](https://github.com/Jorrit09/rewind/releases/latest).
2. Run it. Rewind installs for your account only, without admin rights, and starts right away.

Rewind is not signed yet, so Windows may show "Windows protected your PC". Click **More info** and then **Run anyway**. This message goes away once the releases are signed.

Rewind starts when you sign in and updates itself: a new version downloads in the background and installs the next time Rewind starts, or when you click **Restart to update** in the app. To remove Rewind, use **Settings > Apps > Installed apps**. Your clips stay where they are.

## Set a hotkey

Rewind has no hotkey until you choose one. On the first start the settings file opens: remove the `#` in front of `hotkey` and pick a key, for example:

```toml
hotkey = "Alt+F10"
```

Save the file and Rewind uses the new key right away. You can open the settings again from the tray icon: right-click it and choose **Settings**, or click the gear in the app.

Press the hotkey to save a clip. Clips go to `Videos\Rewind`, in a folder per game. While you are not playing, Rewind makes saved clips smaller in the background; the original is replaced only once the smaller version has been checked.

## Your clips

Open Rewind from the Start menu or by clicking its tray icon. It keeps recording when you close the window.

- Browse your clips by day or by game, and hover a clip to preview it.
- Click a clip's star to keep it in **Favorites**.
- Right-click a clip to rename it, open its folder or move it to the trash.
- The bottom of the sidebar shows the free space on your disk and whether Rewind is recording. Click the status to pause or resume.

## Settings

All settings live in `%LocalAppData%\Rewind\config.toml`, with a short explanation next to each one. The most useful:

| Setting | Default | What it does |
| --- | --- | --- |
| `hotkey` | none | The key that saves a clip |
| `buffer-seconds` | `45` | How many seconds a clip keeps |
| `output-dir` | `Videos\Rewind` | Where clips are saved |
| `microphone` | `true` | Record your microphone as a separate track |
| `autostart` | `true` | Start Rewind when you sign in |
| `run-as-admin` | `false` | Start with admin rights, so the hotkey also works in games that run as administrator |
| `check-for-updates` | `true` | Look for new versions on GitHub |
| `fps` | `"monitor"` | Frames per second to record, or a number such as `60` for smaller clips |
| `shrink-clips` | `true` | Make saved clips about half the size while you are not playing |
| `shrink-fps` | `60` | Frames per second of shrunk clips, or `"original"` to keep them all |

If a game is not recognised, add it under `[games]` in the same file.

## Privacy

Rewind sends no telemetry. Clips and logs stay on your computer. The only connection it makes is to GitHub, to look for new versions, and you can turn that off with `check-for-updates = false`.

## License

[GPL-3.0](LICENSE)
