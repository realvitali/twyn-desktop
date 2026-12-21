# Twyn

Twyn is an AI assistant that runs on your own computer, in your terminal. It picks a model that fits your hardware, downloads it, and can check your computer, work with your files and search the web for you, asking before it changes anything.

**Status: early alpha.** Expect rough edges and keep backups of anything important.

## Download

| On | Download |
| --- | --- |
| **Windows** | **[Download Twyn for Windows](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Windows.exe)** |
| **Mac** (M1 or newer) | **[Download Twyn for Mac](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Mac.dmg)** |
| **Linux** | **[Pick the right one for your Linux](docs/LINUX.md)** |

Open the file and follow the steps. The first time, your computer warns that Twyn isn't from a known publisher (it isn't paid-signed yet): on Windows click **More info → Run anyway**; on a Mac, drag Twyn to Applications, then right-click it and choose **Open**. Twyn updates itself after that.

Prefer the terminal? [Windows](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Terminal-Windows.exe) · [Mac](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Terminal-Mac) · [Linux](docs/LINUX.md#prefer-the-terminal)

## What it does

- **Runs on the computer you have.** Twyn scans your memory, processor and graphics card and suggests models that will run at a usable speed, from 4 GB laptops to workstations.
- **Gets things done.** Ask it to check disk space, find files, update software or look something up. Commands and file writes need your approval first.
- **Works through longer jobs** step by step, and tells you where it stopped if it can't finish.
- **Remembers long conversations.** It keeps as much of the chat as your hardware can hold, up to 262k tokens, and sums up older parts so earlier details aren't lost.
- **Gets to know you.** Your twyn has a name you choose and a Me page of what it knows about you: plain text files you can read and edit.
- **Uses models you already run** in Ollama, LM Studio or TabbyAPI, without downloading them again.

## Platforms

| Platform | Status |
| --- | --- |
| Linux x86_64 | Developed and tested here |
| Linux ARM64 | Tested on a DGX Spark |
| Windows x64 | Experimental, not yet tested on real machines |
| macOS Apple Silicon | Experimental, not yet tested |
| macOS Intel | Not supported yet |

Twyn picks the fastest engine your computer can run: CUDA on NVIDIA graphics cards, Vulkan on other graphics cards, Metal on Macs, and the processor otherwise, falling back automatically if one doesn't start.

## Install

Downloads are on the [releases page](https://github.com/realvitali/twyn-desktop/releases).

**The desktop app** is the easiest way in. Download the installer for your computer and double-click it:

| System | Download |
| --- | --- |
| Windows | `Twyn_<version>_x64-setup.exe` (installs for you only, no administrator needed) |
| macOS (Apple Silicon) | `Twyn_<version>_aarch64.dmg` |
| Linux | `Twyn_<version>_amd64.AppImage` or `.deb` |

The installers aren't code-signed by Apple or Microsoft yet, so the first launch shows a warning. On Windows choose **More info → Run anyway**. On a Mac, right-click Twyn in Applications and choose **Open**.

**The terminal app** is a single file: `twyn-<version>-<system>-<chip>` (for example `twyn-0.0.2-alpha-linux-x86_64`). Download it, make it executable (`chmod +x`) and run it. Both apps share chats, your Me page and your twyns; only one runs at a time.

`SHA256SUMS` lists every file's checksum, and `SHA256SUMS.sig` is its signature by the release key (`release-key.pub` in this repository).

To build from source you need a recent stable [Rust](https://rustup.rs):

```sh
git clone https://github.com/realvitali/twyn-desktop
cd twyn-desktop
cargo build --release --locked -p twyn   # the terminal app: ./target/release/twyn
```

The desktop app also needs [Node.js](https://nodejs.org) for its build tools and, on Linux, the WebKitGTK 4.1 development libraries:

```sh
cd desktop && npm ci && npx tauri build
```

The first run walks you through choosing and naming your twyn. It then downloads the AI engine (llama.cpp) and the model you picked, roughly 1 GB for small models and more for large ones. Every download is checked against a fixed SHA-256 checksum before use.

## Using it

Type a message and press Enter.

- **Desktop app:** Ctrl+N starts a new chat, Ctrl+B shows or hides the chat list, Ctrl+D opens the debug drawer. Settings → Sound and Settings → Display (performance mode) tune how it looks and sounds.
- **Terminal app:** **F1** shows the keyboard shortcuts. In a chat, `/home`, `/settings`, `/me`, `/models` and `/new` jump around, and Esc goes back.

`twyn --version` prints the version. Settings → What's new lists the changes in each release.

## Updates

Twyn checks once a day for a new version and tells you when one is out; Settings → Update installs it in one step (the terminal app picks it up the next time you open it, the desktop app restarts itself). Every update is checked against the release key's signature before it's installed. Turn off **Check automatically** in Settings to only check when you ask. A copy built from source only says when a new version is out.

## Privacy

Twyn keeps your chats, your Me page and your models on your computer. Some things do go out:

- **Downloads** of the AI engine come from GitHub, and models from Hugging Face.
- **Update checks** ask GitHub which version is newest, once a day unless you turn them off.
- **Web searches** send your search words to Exa, or to DuckDuckGo and Wikipedia if Exa is unavailable. Pages Twyn opens are fetched from the internet.
- **Models served by another app** (Ollama, LM Studio, TabbyAPI) receive your messages and Me page wherever that app runs.

Twyn reads files and lists folders without asking, except private places such as hidden folders and key files. After it has read your files during a task, it asks before sending anything to the internet. Commands and file writes always ask first.

## Where Twyn keeps things

| System | Folder |
| --- | --- |
| Linux | `~/.local/share/twyn` |
| macOS | `~/Library/Application Support/twyn` |
| Windows | `%LOCALAPPDATA%\twyn` |

Set `TWYN_HOME` to keep everything somewhere else, such as a larger drive. If Twyn runs short of memory, `TWYN_CONTEXT=8192` (or another number) limits how much conversation it holds at once. `NO_COLOR=1` turns off colors and animation, and `TWYN_REDUCED_MOTION=1` calms the animated background.

## Problems

If Twyn crashes, it saves a problem report to your Desktop and copies it to the clipboard. You can also create one any time from Settings → Send a problem report, or with `twyn report`. Reports include versions, hardware and recent logs, never your chats or Me page.

Settings → Send feedback opens a new GitHub issue with the version filled in. Bug reports and ideas are welcome at https://github.com/realvitali/twyn-desktop/issues.

## Uninstall

Settings → Factory reset erases everything Twyn stored. Then remove the program: on Windows through Settings → Apps (the desktop app) or by deleting the file (the terminal app), on a Mac by moving Twyn to the Trash, and on Linux by deleting the AppImage or file (or `sudo apt remove twyn` for the .deb). You can also delete the folder listed above.

## Models and licenses

Twyn's own code is under the MIT license (see `LICENSE`). The desktop app bundles [three.js](https://threejs.org) (MIT, `desktop/ui/vendor/three/LICENSE`) the [Geist](https://vercel.com/font) font (SIL Open Font License, `desktop/ui/GEIST-LICENSE.txt`) and its own sound effects, made with [ElevenLabs](https://elevenlabs.io); the AI engine is [llama.cpp](https://github.com/ggml-org/llama.cpp) (MIT), downloaded on first use. Each model has its own license, shown on its Hugging Face page. Most are Apache-2.0, and some, like Liquid's LFM models, have their own terms.

The model catalog lives in `models.json`. `scripts/catalog.py` adds and checks entries: it only accepts GGUF files from trusted publishers, pins each one to an exact version and checksum, and refuses anything Hugging Face's scan flags.

## Releasing

Set the new version in `Cargo.toml` (`[workspace.package]`), add its notes to the top of `CHANGELOG.md`, and push a tag like `v0.0.3-alpha`. The release workflow builds both apps for every system, signs them with the release key (kept as the `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` repository secrets) and leaves a draft release. Publishing the draft is what makes Twyn offer the update to everyone.

## Contributing

Issues and pull requests are welcome. Before sending a change, run:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```
