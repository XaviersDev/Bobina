<p align="center">
  <br>
  <img src="docs/icon.svg" alt="" width="128">
</p>

<h1 align="center">Bobina</h1>

<p align="center">
  <b>A light screen recorder with instant replay for Windows.</b><br>
  Written in Rust, zero ads, from 37 MB of video memory at 1080p 60.
</p>

<p align="center">
  <a href="https://github.com/XaviersDev/Bobina/releases/latest"><img src="https://img.shields.io/github/v/release/XaviersDev/Bobina?label=version&labelColor=555&color=ff1622" alt="version" height="26"></a>
  <a href="https://github.com/XaviersDev/Bobina/releases"><img src="https://img.shields.io/github/downloads/XaviersDev/Bobina/total?label=downloads&labelColor=555&color=ff1622" alt="downloads" height="26"></a>
  <a href="https://github.com/XaviersDev/Bobina/stargazers"><img src="https://img.shields.io/github/stars/XaviersDev/Bobina?style=flat&label=stars&labelColor=555&color=ff1622" alt="stars" height="26"></a>
  <a href="https://github.com/XaviersDev/Bobina/releases/latest"><img src="https://img.shields.io/badge/Windows-10%20%7C%2011-ff1622?labelColor=555" alt="Windows 10, 11" height="26"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/written%20in-Rust-ff1622?labelColor=555" alt="Rust" height="26"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-ff1622?labelColor=555" alt="MIT" height="26"></a>
</p>

<p align="center">
  <img src="docs/img/en.webp" alt="Overlay">
</p>

<p align="center">
  <a href="https://github.com/XaviersDev/Bobina/releases/latest/download/bobina-setup.exe">Download</a>
  &nbsp;&nbsp;&nbsp;
  <a href="https://github.com/XaviersDev/Bobina/releases/latest">Portable version</a>
  &nbsp;&nbsp;&nbsp;
  <a href="https://xaviersdev.github.io/Bobina/">Website</a>
  &nbsp;&nbsp;&nbsp;
  <a href="https://fluxer.gg/tsNKkV1B">Fluxer</a>
  &nbsp;&nbsp;&nbsp;
  <a href="README.ru.md">Русский</a>
</p>

## Features

- recording and instant replay on NVIDIA, AMD and Intel (beta)
- an editor: trim, split, join, texts, stickers and pictures. The video is copied as it is; only the frames next to a cut and those with something on them are encoded again. The film can be made 16:9, 9:16, 1:1, 4:5 or 4:3, and other videos can be joined in; those are encoded anew
- H.264, HEVC, AV1, up to 4K and 240 fps
- HEVC and AV1 with 10 bits a colour on NVIDIA
- the frames that DLSS adds are recorded too. On RTX 50 cards this costs frames in the game, and it can be turned off
- FPS, load, temperature and memory over the game
- a folder for every game
- an HDR screen is recorded in ordinary colours
- the overlay does not take the focus from the game
- the bitrate is a ceiling: a calm picture takes less
- a recording goes on when the game changes the resolution
- computer sound and microphone, together or on separate tracks
- 11 languages
- a portable version that keeps its settings beside itself
- updates itself when it starts, this can be turned off
- an MP4 opens even if the computer went off in the middle

## Shortcuts

| | |
| --- | --- |
| Overlay | Alt Z |
| Record | Alt F9 |
| Replay | Alt Shift F10 |
| Save replay | Alt F10 |
| Screenshot | Alt F1 |
| Microphone | Alt M |
| Statistics | Alt R |

Except for the microphone they are the same as in the NVIDIA overlay. If that is on, Bobina says so and offers to turn it off. NVIDIA App turns it back on.

## Building

Rust and Visual Studio Build Tools, then `build.bat`.

`bobina --check report.txt` records a few seconds with every codec and writes down the result.

The website is built by `python site/build.py`; another address can be given as the first argument.

GitHub builds the releases: `git tag v0.5.1`, `git push --tags`, or a new release on the website with that tag. The program takes its updates from there and checks the SHA-256.

## Origin

Bobina grew out of [FrameVault](https://github.com/MIANHANZALA/FrameVault) (MIT): the work with NVENC, AAC and the base of the MP4 and MKV writers. Inter font, SIL OFL 1.1.
