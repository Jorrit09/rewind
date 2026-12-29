# Rewind

Rewind keeps the last moments of your game in memory and saves them as a clip when you press a hotkey. It records on your graphics card, so games keep their frame rate. It is free, open source and works offline.

## Requirements

- Windows 11
- An NVIDIA (RTX 20 series or newer) or AMD (RX 5000 series or newer) graphics card

On a PC without such a card the app opens and tells you so, but it cannot record.

## Install

1. Download `Rewind.App-win-Setup.exe` from the [latest release](https://github.com/Jorrit09/rewind/releases/latest).
2. Run it. Rewind installs for your account only, without admin rights, and starts right away.

Rewind is not signed yet, so Windows may show "Windows protected your PC". Click **More info** and then **Run anyway**. This message goes away once the releases are signed.

Rewind starts when you sign in and updates itself: a new version downloads in the background and installs the next time Rewind starts, or when you click **Restart to update** in the app. To remove Rewind, use **Settings > Apps > Installed apps**. Your clips stay where they are.

## Set a hotkey

Rewind has no hotkey until you choose one. On the first start it asks for one: press the key you want, on its own or with Ctrl, Alt or Shift. You can change it later in **Settings**.

Press the hotkey to save a clip. Clips go to `Videos\Rewind`, in a folder per game. While you are not playing, Rewind makes saved clips smaller in the background; the original is replaced only once the smaller version has been checked.

## Your clips

Open Rewind from the Start menu or by clicking its tray icon. It keeps recording when you close the window.

- Browse your clips by day or by game, and hover a clip to preview it.
- Click a clip to play it. Drag the timeline to find a moment, and use the buttons for full screen, speed and the sound of the game, other programs and your microphone.
- In the player, use Space to pause, the arrow keys to skip, Ctrl with the arrow keys for the previous or next clip, `,` and `.` to go frame by frame, F for full screen and Esc to go back.
- Click the scissors in the player to keep only a part of a clip. Drag the start and the end, click **Save** and choose a new clip or replace this one.
- Click a clip's star to keep it in **Favorites**.
- Right-click a clip to rename it, open its folder or move it to the Recycle Bin.
- The bottom of the sidebar shows the free space on your disk and whether Rewind is recording. Click the status to pause or resume.

## Settings

Click the gear in the app, or right-click the tray icon and choose **Settings**. Changes work right away.

- **Recording**: your hotkey, the clip length (10 to 600 seconds), the monitor, the frame rate and your microphone.
- **Clips**: the folder your clips go to, and whether Rewind makes them smaller while you are not playing.
- **Games**: add a game that Rewind does not recognise, or a program that is not a game.
- **General**: start with Windows, run as administrator and automatic updates.

If the hotkey doesn't work in a game, turn on **Run as administrator**: some games run with admin rights themselves.

Prefer a text file? The same settings are in `%LocalAppData%\Rewind\config.toml`, with a short explanation next to each one. **Settings file** under **About** opens it. It also has `shrink-fps`: clips that were made smaller keep every frame, or fewer to save more space. Rewind applies your changes as soon as you save the file.

## Privacy

Rewind sends no telemetry. Clips and logs stay on your computer. The only connection it makes is to GitHub, to look for new versions, and you can turn that off with **Automatic updates** in Settings.

## License

[GPL-3.0](LICENSE)
