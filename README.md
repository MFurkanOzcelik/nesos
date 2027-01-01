<img src="docs/media/hero.en.svg" width="100%" alt="Nesos: a small island at sunset. The pill above it grows into the music, a permission Claude asks for, the command bar and a timer.">

<p align="center">
For Windows. Your music, notifications, clipboard, phone<br>and everyday tools are one move away.
</p>

<p align="center">
<a href="https://github.com/MFurkanOzcelik/nesos/releases/latest"><b>Download for Windows</b></a>
&nbsp;·&nbsp; <a href="README.tr.md">Türkçe</a>
&nbsp;·&nbsp; <a href="https://github.com/MFurkanOzcelik/nesos/releases">What's new</a>
</p>

*Nesos* is Greek for “island”. The app used to be called Adacık. Its interface is in English and Turkish.

## From 175 MB to 9 MB

<img src="docs/media/memory.en.svg" width="100%" alt="175 squares, each 1 MB of memory. 166 fall away and the 9 that stay become the island's pill.">

The first version was built with Electron. Nesos 1.4 was written from scratch in Rust and has no browser engine inside.

<sub>Measured the same way on the same PC: private bytes, island closed, 15 seconds after the start. Electron 1.3.0: 175 MB, without its helper process. Nesos 1.4.0: 8.9–9.5 MB in five runs; 1.5.0: 9.4–9.7 MB in three runs. It grows by a few MB as you open and use its pages.</sub>

## What it does

<img src="docs/media/tiles.en.svg" width="100%" alt="Six tiles: music, synced lyrics, timer, clipboard history, phone link and Claude status.">

**Closed**, it shows the time, the battery and the song that is playing. Notifications, downloads, headphones, volume and brightness changes, and camera or microphone use appear on it for a moment. Copy a sign-in code right from there, or turn the wheel over the island to change the volume.

**Move the mouse over it** and it opens:

- **Music:** control the app that is playing, follow the lyrics, switch between players. With Spotify Premium you can connect it once, then find and play songs from the island.
- **Command bar:** type `10 min tea`, `tomorrow 3 pm dentist`, a sum or the name of an app. Dates add up too: `today + 90`. It uses no AI, and what you type stays on your PC unless you pick **Search the web**.
- **Clipboard and screenshots:** search, filter and pin what you copied; take the text out of a screenshot or send it to your phone.
- **Phone:** scan a QR code, then send files and messages. Nothing to install on the phone.
- **Reminders:** write what to remember, or drop a link or a file on the island; it comes back at the time you choose.
- **Claude Code:** see which session is working, and answer its permissions and questions from the island.
- **Calendar:** reminds you before an event and has a **Join** button when it is a video call (Meet, Zoom, Teams and others).
- **Tools:** notes and to-dos, calendar, weather, translation, currency and gold, calculator, QR codes for links or Wi-Fi, text tools, colour picker, text capture, file shelf, volume per app, system monitor and quick launch.

You can move, resize and hide the tiles, and pick one of four sizes for the island itself. You also choose how much shows through the glass and how fast things move. There is a dark and a light theme, and the accent colour can come from Windows or your wallpaper.

| Shortcut | What it does |
|---|---|
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>K</kbd> | Command bar |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>V</kbd> | Clipboard history |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>O</kbd> | Get the text from a part of the screen |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>R</kbd> | Pick a colour from the screen |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>H</kbd> | New reminder |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>M</kbd> | New note |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>C</kbd> | Translation |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>Z</kbd> | Timer |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>F</kbd> | File shelf |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>S</kbd> | Find a song (with Spotify connected) |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>D</kbd> | Do not disturb, on or off |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>N</kbd> | Keep the panel open |

Each one can be switched off in the settings.

## Install

1. Download `Nesos-Setup` from the [latest release](https://github.com/MFurkanOzcelik/nesos/releases/latest) and run it.
2. Move the mouse to the island at the top centre of your screen.
3. If Windows asks, allow notification access. The island can only show notifications with it.

The installer is not signed. If Windows SmartScreen warns you, choose **More info → Run anyway**.

If you have Adacık, install Nesos and answer **Yes** if it asks to remove the old version. Your settings and notes stay. New versions download in the background; you can turn this off in Settings.

Built and tested on Windows 11. Not tested on Windows 10.

## Privacy

No account, no telemetry, no ads. Your settings, notes, clipboard and notification history stay on your PC, in `%APPDATA%\klon-notch`.

The phone link works only inside your own network and is end-to-end encrypted. Every phone has its own key.

<details>
<summary><b>Features that go online, and what they send</b></summary>
<br>

| Feature | Service | What is sent |
|---|---|---|
| Weather | [Open-Meteo](https://open-meteo.com) | Your city's coordinates; the name you type when you look for a city |
| Automatic location | [ipwho.is](https://ipwho.is), else [GeoJS](https://www.geojs.io) | Your IP address; not used once you pick a city |
| Lyrics (off at first) | [LRCLIB](https://lrclib.net) | The song's title, artist and length |
| Song search (if you connect it) | [Spotify](https://developer.spotify.com) | The words you search for and playback commands |
| Currency | [ExchangeRate-API](https://www.exchangerate-api.com); gold and the daily change from [currency-api](https://github.com/fawazahmed0/exchange-api) (jsDelivr) | Only the request for the day's rates |
| Translation | Google Translate, [MyMemory](https://mymemory.translated.net) | The text you translate |
| Calendar links | The server of the link you add | The request for the calendar |
| Quick launch icons | The site you add | The request for its page and icon |
| Web row of the command bar | Google or the site you name, in your browser | The words, when you pick that row |
| Updates | GitHub | The version check and the download |

Turning on Claude status adds hooks to Claude Code's settings file. They report only to Nesos on your own PC.

</details>

Found a security problem? Please don't open a public issue, [report it privately](https://github.com/MFurkanOzcelik/nesos/security/advisories/new).

## Build from source

You need Windows and [Rust](https://rustup.rs) 1.95 or newer.

```powershell
git clone https://github.com/MFurkanOzcelik/nesos.git
cd nesos
cargo build --release
.\target\release\adacik.exe
```

The interface is drawn by Slint's software renderer and talks to Windows directly through Win32 and WinRT. The modules and the decisions behind them are in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) (in Turkish).

## License

Nesos is free software under the [GNU GPL, version 3](LICENSE). You may use, study and change it; if you pass on a changed version, its source has to be open under the same license.

The phone page uses [TweetNaCl.js](https://github.com/dchest/tweetnacl-js).

<a href="https://slint.dev"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/media/made-with-slint-dark.svg"><img src="docs/media/made-with-slint-light.svg" height="60" alt="Made with Slint"></picture></a>
