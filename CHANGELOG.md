# Changelog

All notable changes to Rewind are listed here. Versions follow [Semantic Versioning](https://semver.org/).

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
