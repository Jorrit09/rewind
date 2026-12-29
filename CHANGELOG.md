# Changelog

All notable changes to Rewind are listed here. Versions follow [Semantic Versioning](https://semver.org/).

## 0.9.1

- **Choose where your clips go** The first start now asks for your clips folder, and shows how many clips it found there.
- **Pause without leaving full screen** Only a quick double click opens or closes full screen. Pausing and playing again keeps it open.
- **No mouse over your clip** The mouse pointer now disappears in full screen when you leave it still.

## 0.9.0

- **Your clips are safer** Favorites stay when a drive is missing for a moment. A clip that cannot be saved in your folder goes to another one, and moves back later.
- **Keeps recording** Changing a setting no longer clears the last seconds, and recording goes on when the screen or sound is gone for a moment.
- **Smoother and lighter** 60 fps is now really 60, 120 fps is steadier, and the encoder of your graphics card has less to do.
- **Right colors for HDR** HDR videos in your clips folder no longer look pale, and phone videos are shown upright.
- **Quicker to open** Your clips are there right away, and the first clip opens without a hitch.
- **Easier to use** The menus and buttons are more alike, and you can go through the app with the Tab key.

## 0.8.0

- **Keep the best part** Click the scissors in the player, drag the start and end, and save. It keeps the quality of your clip.
- **New clip or replace** Save the part next to the original, or keep only that part. You can undo a replace.
- **Hear and see your cut** Only the part you chose plays, over and over, until it is right.

## 0.7.1

- **Turn the game down, not your friends** The game now has its own volume in new clips. Voice chat, music and everything else are under Other sound.
- **Clips in the right folder** A game that was missed while it was starting is now found within a few seconds.

## 0.7.0

- **Watch clips in Rewind** Click a clip to play it right away, also in full screen.
- **Find the moment** Drag the timeline, slow a clip down or step through it frame by frame.
- **Set the sound per track** Turn the game or your microphone up, down or off.
- **Go through your clips** Jump to the previous or next clip without leaving the player.
- **Smoother small clips** Clips that Rewind makes smaller keep every frame. They take up more space than before.

## 0.6.2

- **Smooth clips** Clips no longer freeze for a moment every second or so while the sound plays on. Clips you already have stay as they are.

## 0.6.1

- **No more crash at the start** Rewind now starts on graphics cards that cannot record in AV1, such as the RTX 30 series.

## 0.6.0

- **Settings in the app** Click the gear to change your hotkey, clip length and more.
- **A quick start** Rewind helps you choose a hotkey the first time.
- **Move your clips** Pick another folder and bring your clips along.
- **Fix how games are found** Add a game Rewind misses, or leave a program out.
- **Back to your main screen** Close a game and Rewind records your main screen again.
- **Know if your PC can record** Rewind tells you when your graphics card is not supported.

## 0.5.0

- **All your clips in one place** Browse them by day or game, and hover a clip to preview it.
- **Rename and star clips** Give a clip a name and keep the best ones in Favorites.
- **Undo a delete** Clips go to the trash first, so you can bring one back.
- **See that it records** The app shows whether Rewind is recording. Click the status to pause or resume.
- **Update when you want** Click Restart to update as soon as a new version is ready.

## 0.4.2

- Fixes Rewind 0.4.0 and 0.4.1 not starting after installing or updating, because a file was missing from the installer. Those versions cannot update themselves: download `Rewind.App-win-Setup.exe` from the GitHub release page and run it once. Your clips and settings stay as they are.

## 0.4.1

- Uses much less memory while recording: about 260 MB less on a 3440x1440 screen, mostly because the NVIDIA encoder no longer uses B-frames. Clips can be slightly larger before they are shrunk.

## 0.4.0

Rewind now makes saved clips smaller on its own, while you are not playing.

- Shrinks each saved clip to AV1 with Opus audio at 60 frames per second, which usually makes it about half the size without a visible difference. On NVIDIA RTX 40 and newer it runs entirely on the graphics card and takes about half a minute for a 45 second 1440p clip, leaving the processor almost idle; other pcs use the processor. The new `shrink-fps` setting picks another frame rate, or keeps the original one. It only runs after the pc has been idle for a minute, never while a game or a fullscreen app is in focus or the laptop runs on battery, and stops within a second when one starts. On the processor it runs at the lowest priority on part of the cores.
- Replaces a clip only after the smaller version has been checked, and keeps its name and dates. A clip that is open in a player is replaced once it is closed. If the smaller version is not at least 10 percent smaller, the original stays. The `shrink-clips` setting turns this off.
- Shows the progress in the tray menu, for example "Shrinking 2 of 5".
- Saves clips exactly as long as `buffer-seconds`, instead of up to two seconds longer.
- Plays a short sound when a clip is saved, or a falling one when it is not, while a game runs in exclusive fullscreen. No window can appear on top of such a game, so the banner cannot be seen there. In borderless fullscreen the banner shows as before.
- Fixes a rare memory error when writing the audio of a clip, which could make Rewind crash.

## 0.3.1

A maintenance release without changes for users. It is the first version that Rewind 0.3.0 updates to on its own.

## 0.3.0

Rewind now comes with an installer and keeps itself up to date.

- Installs per user from `Rewind.App-win-Setup.exe` on the GitHub release page, without admin rights, and adds Rewind to the Start menu. Uninstalling removes everything except your clips.
- Starts when you sign in to Windows. The new `run-as-admin` setting starts Rewind with admin rights instead, so the hotkey also works in games that run as administrator; Windows asks for those rights once. Rewind shows a banner when the game in focus runs as administrator.
- Looks for a new version on GitHub every few hours. It downloads in the background, never while a game is in focus, and installs the next time Rewind starts. The `check-for-updates` setting turns this off.
- Keeps recording without a hotkey and shows a banner that asks you to set one. The first time, the settings file opens so you can set one.
- Adds Settings to the tray menu, which opens `config.toml`. Rewind applies changes as soon as you save the file, and keeps running with the default settings when the file has an error, with a banner that names the line.
- Shows the version in the tray menu, or the version that installs on the next start.
- Shows the "Clip saved" banner as soon as you press the hotkey. The clip is written in the background, and a second banner follows if that fails.
- Names games from launchers it does not read, like HoYoPlay, after the name Windows lists for them. A game known only by its file name gets a readable name, so `GenshinImpact` becomes "Genshin Impact".

## 0.2.0

A recorder you can use every day, still without a settings window.

- Detects the game in focus from Steam, Epic and Windows game data, with a manual list in the config to add or exclude programs.
- Saves clips in a folder per game, named after the game and the time; clips without a game go to `Desktop`.
- Records the monitor with the game on it, or a fixed monitor, and restarts cleanly when the monitor or resolution changes.
- Shows a short banner after saving a clip, or when saving fails. The banner never appears in clips.
- Adds a tray icon to pause and resume recording, open the clips folder and quit.
- Runs one instance at a time, restarts after a crash and comes back after sleep. A clip that is being saved is finished before signing out or shutting down.
- Records the microphone next to the game audio. Clips get three tracks: game and microphone mixed, game only, and microphone only. The microphone can be turned off or chosen in the config, closes while paused and reconnects when it comes back.

## 0.1.0

- Keeps the last 45 seconds of the main monitor with system audio and saves them as an MP4 with a hotkey.
- Encodes on the GPU with NVIDIA NVENC or AMD AMF (AV1 where supported, otherwise HEVC), with no noticeable FPS impact.
