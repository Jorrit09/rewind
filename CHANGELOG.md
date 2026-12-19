# Changelog

All notable changes to Rewind are listed here. Versions follow [Semantic Versioning](https://semver.org/).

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
