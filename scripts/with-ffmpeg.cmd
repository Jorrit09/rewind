@echo off
set "PATH=%~dp0..\ffmpeg\bin;%PATH%"
%*
exit /b %errorlevel%
