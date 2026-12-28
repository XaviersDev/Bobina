<p align="center">
  <br>
  <img src="docs/icon.svg" alt="" width="128">
</p>

<h1 align="center">Bobina</h1>

<p align="center">
  <b>Лёгкая запись экрана и мгновенный повтор для Windows.</b><br>
  Написана на Rust, без рекламы, от 37 МБ видеопамяти при 1080p 60.
</p>

<p align="center">
  <a href="https://github.com/XaviersDev/Bobina/releases/latest"><img src="https://img.shields.io/github/v/release/XaviersDev/Bobina?label=version&labelColor=555&color=ff1622" alt="version" height="26"></a>
  <a href="https://github.com/XaviersDev/Bobina/stargazers"><img src="https://img.shields.io/github/stars/XaviersDev/Bobina?style=flat&label=stars&labelColor=555&color=ff1622" alt="stars" height="26"></a>
  <a href="https://github.com/XaviersDev/Bobina/releases/latest"><img src="https://img.shields.io/badge/Windows-10%20%7C%2011-ff1622?labelColor=555" alt="Windows 10, 11" height="26"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/written%20in-Rust-ff1622?labelColor=555" alt="Rust" height="26"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-ff1622?labelColor=555" alt="MIT" height="26"></a>
</p>

<p align="center">
  <img src="docs/img/ru.webp" alt="Оверлей">
</p>

<p align="center">
  <a href="https://github.com/XaviersDev/Bobina/releases/latest/download/bobina-setup.exe">Скачать</a>
  &nbsp;&nbsp;&nbsp;
  <a href="https://github.com/XaviersDev/Bobina/releases/latest">Портативная версия</a>
  &nbsp;&nbsp;&nbsp;
  <a href="https://xaviersdev.github.io/Bobina/ru/">Сайт</a>
  &nbsp;&nbsp;&nbsp;
  <a href="https://fluxer.gg/tsNKkV1B">Fluxer</a>
  &nbsp;&nbsp;&nbsp;
  <a href="README.md">English</a>
</p>

## Что умеет

- запись и мгновенный повтор на NVIDIA, AMD и Intel (бета)
- редактор: обрезка, разрезы, склейка, текст, стикеры и картинки. Видео копируется без пережатия, заново собираются только кадры у разреза и те, на которых что-то нарисовано. Можно сделать 16:9, 9:16, 1:1, 4:5 или 4:3 и приклеить чужое видео, тогда оно пережимается
- H.264, HEVC, AV1, до 4K и 240 кадров
- на NVIDIA HEVC и AV1 в 10 бит
- кадры, которые добавляет DLSS, попадают в запись. На RTX 50 игра теряет на этом часть FPS, это можно выключить
- FPS, загрузка, температура и память поверх игры
- у каждой игры своя папка
- HDR-экран пишется в обычных цветах
- оверлей поверх игры, фокус он не забирает
- битрейт это потолок: спокойная картинка весит меньше
- запись не обрывается, когда игра меняет разрешение
- звук компьютера и микрофон, вместе или отдельными дорожками
- 11 языков
- портативная версия: настройки лежат рядом с программой
- обновляется сама при запуске, это можно выключить
- MP4 открывается, даже если компьютер выключился посреди записи

## Клавиши

| | |
| --- | --- |
| Оверлей | Alt Z |
| Запись | Alt F9 |
| Повтор | Alt Shift F10 |
| Сохранить повтор | Alt F10 |
| Снимок | Alt F1 |
| Микрофон | Alt M |
| Статистика | Alt R |

Кроме микрофона они такие же, как у оверлея NVIDIA. Если он включён, Bobina покажет это и предложит его отключить. Включить обратно можно в NVIDIA App.

## Сборка

Rust и Visual Studio Build Tools, потом `build.bat`.

`bobina --check report.txt` записывает несколько секунд каждым кодеком и пишет, что получилось.

Сайт собирает `python site/build.py`, адрес можно передать первым параметром.

Выпуск собирает GitHub: `git tag v0.5.1`, `git push --tags`, или новый выпуск с этим тегом на сайте GitHub. Программа берёт обновления оттуда же и сверяет SHA-256.

## Откуда код

Bobina выросла из [FrameVault](https://github.com/MIANHANZALA/FrameVault) (MIT). Оттуда работа с NVENC, AAC и основа записи в MP4 и MKV. Шрифт Inter, лицензия SIL OFL 1.1.
