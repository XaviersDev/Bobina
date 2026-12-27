# Bobina

Screen recorder with instant replay for Windows. Written in Rust. NVIDIA, AMD and Intel (beta). From 37 MB of video memory at 1080p 60.

[Download](https://github.com/XaviersDev/Bobina/releases/latest/download/bobina-setup.exe), [website](https://xaviersdev.github.io/Bobina/), [community on Fluxer](https://fluxer.gg/tsNKkV1B), [Русский](README.ru.md)

![Overlay](docs/img/en.webp)

- recording and instant replay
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

GitHub builds the releases: `git tag v0.5.0`, `git push --tags`, or a new release on the website with that tag. The program takes its updates from there and checks the SHA-256.

## Origin

Bobina grew out of [FrameVault](https://github.com/MIANHANZALA/FrameVault) (MIT): the work with NVENC, AAC and the base of the MP4 and MKV writers. Inter font, SIL OFL 1.1.
