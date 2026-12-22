# Twyn

Twyn is an AI assistant that runs on your own computer, on the desktop or in your terminal. It helps you pick a model that fits your hardware, check your computer, work with files and search the web. By default, it asks before running commands or writing files.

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

- **Model suggestions.** Twyn estimates response speed from your processor, available memory and graphics card. It can leave the recommendation blank if no model clears the checks. Actual speed depends on your hardware, other apps and the length of the conversation.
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

Twyn aims for at least 8 generated tokens per second. In Models, a measured warm-up or benchmark below 40 prompt tokens per second, or a benchmark below 8 generated tokens per second, rules out the recommendation. These are estimates and local observations, not guarantees. You can still choose a different model manually. Tiny catalog models get shorter instructions and up to four decision rounds, requesting one tool at a time and stopping for a summary after a change.

## Using it

Type a message and press Enter.

- **Desktop app:** Ctrl+N starts a new chat, Ctrl+B shows or hides the chat list, Ctrl+D opens the debug drawer. Settings → Sound & display includes a Test button beside Performance mode. Settings → Access controls permissions and Lockdown.
- **Wake Twyn:** Keep typing while Twyn reconnects. Select **Wake Twyn** to retry now. On Linux, Twyn can ask to start an installed TabbyAPI user service. Find server details and custom ports under **Models → Advanced settings**.
- **Lockdown:** Use installed Twyn models or models already loaded in TabbyAPI, Ollama or LM Studio on this computer. Twyn checks the local address and model status before sending messages. It blocks network servers and models marked as cloud-hosted. Only use local apps you trust: Twyn cannot prevent another app from forwarding data. The local Worldpapers HUD remains available. Web access, downloads, updates, file and command tools, and routines pause.
- **Integrations:** In desktop Settings → Integrations, place Twyn on a scanned Worldpapers desktop on Linux with Cinnamon. Return there to disconnect it. The twyn.chat and DeCloud entries are previews only.
- **Terminal app:** **F1** shows the keyboard shortcuts. In a chat, `/home`, `/settings`, `/me`, `/models` and `/new` jump around, and Esc goes back.

`twyn --version` prints the version. On desktop, open Settings → Updates → What's new for release notes. In the terminal, use Settings → What's new.

`twyn ask "question"` runs without an interactive approval dialog. It declines approval prompts by default. `--yes` permits supported simple commands and ordinary file writes, including overwrites. Explicit Ask rules, deletions, private files, new routines and administrator actions still require interactive review. Use `twyn ask --help` for options.

Open **Settings → Access → Tool activity** or run `twyn activity` to review the latest 30 requests. Match the receipt number in chat to the record. Calls from the same request share a run ID. **Completed** means the tool returned successfully. **Verified change** means Twyn also checked saved file contents or confirmed a supported single deletion. **Dispatched, outcome unknown** can mean a tool is still running or its result was lost. Choose **Unknown outcomes** or run `twyn activity --unresolved` to see all retained dispatches with missing results. Inspect the affected file, routine or system state before retrying. Opening activity never repeats a command.

## Updates

Twyn checks once a day for a new version. On desktop, open Settings → Updates. In the terminal, use Settings → Update. Twyn verifies the release signature before installing an update. The desktop app restarts itself; reopen the terminal app to use its new version. Turn off **Check automatically** to check only when you ask.

## Privacy

Twyn keeps your chats, your Me page and your models on your computer. Some things do go out:

- **Downloads** of the AI engine come from GitHub, and models from Hugging Face.
- **Update checks** ask GitHub which version is newest, once a day unless you turn them off.
- **Web searches** send your search words to Exa, or to DuckDuckGo and Wikipedia if Exa is unavailable. Pages Twyn opens are fetched from the internet.
- **Models served by another app** (Ollama, LM Studio, TabbyAPI) can receive chat history, Me, tool results and routine data. Loopback servers can forward data independently. Other addresses require approval each session: choose **Review network servers** in Models or press **N** in the terminal model picker. `twyn ask` requires exclusive access to the profile and cannot approve network servers.

The local receipt table keeps roughly 1,000 recent records, including timestamps, tool type, administrator flag, status, client, run ID and a chat number when available. It contains no command arguments, file paths or output. These can still appear in the chat itself. Deleting a chat removes its link to the receipts. Factory reset clears the receipts.

Twyn reads files and lists folders without asking, except private places such as hidden folders and key files. After reading a file during a task, it asks before using the web tools. Check the exact command before approving it: the short description can miss details.

**Permissions** in Settings apply to the selected model. Safe asks before commands and writes. Auto allows ordinary writes, supported simple commands, built-in system checks and selected read-only Unix disk queries without approval, including overwriting files. Unsafe also permits a single plain `rm`, `unlink` or `rmdir` target on Unix without flags. These changes can be permanent. Administrator access, other complex commands, private file requests and explicit Ask rules still require review. Switching models resets permissions to Safe.

The file tool saves UTF-8 text up to 4 MiB. Blank writes require explicit approval. On Linux and macOS it checks the original again before replacing it. Avoid concurrent edits during saving. On Windows choose a new filename in an existing folder. Shell commands have separate permissions and do not use these file protections.

After a failed file read or supported diagnostic, the model can try one different read-only check under the same permission rules. Declining a request, running an administrator command or encountering a failed write ends tool use for that turn. The model can still explain the outcome. Check for partial changes before trying again.

**Administrator access:** Never type a computer password into Twyn. On Linux, review one command at a time. Twyn starts `/usr/bin/pkexec` directly. Your desktop's authentication agent handles any password prompt. Check the program and arguments before authenticating. Unattended `twyn ask --yes` requests cannot grant administrator access.

Supported diagnostics include `sudo id`, `sudo id -u`, `sudo du -xhd1 /var`, `sudo journalctl --disk-usage`, `sudo lsblk -f` and `sudo systemctl --failed --no-pager`. Folder scans accept one literal absolute path, stay on one filesystem and show protected folder names and sizes in chat. Use `-xhd2` for two levels or `-xsh` for a total. Pipes and redirects are unsupported. APT index updates and `apt` or `apt-get` installs with `-y` and plain package names also require individual approval. Installing packages allows them to run code as root.

**Worldpapers on Cinnamon:** When you enable the companion, the HUD can show the latest three exchanges and stream your current conversation as Twyn replies. Anyone who can see your desktop can see an open HUD. Use the App/HUD switch to return to the dedicated HUD chat. The desktop and HUD share rotation and animation while the app is visible. Twyn includes the local time, elapsed time in the chat, permission settings and a short description of saved object positions in the model context. It does not capture the screen or include linked folder targets or note contents in that description.

## Where Twyn keeps things

| System | Folder |
| --- | --- |
| Linux | `~/.local/share/twyn` |
| macOS | `~/Library/Application Support/twyn` |
| Windows | `%LOCALAPPDATA%\twyn` |

Set `TWYN_HOME` to keep everything somewhere else, such as a larger drive. If Twyn runs short of memory, `TWYN_CONTEXT=8192` (or another number) limits how much conversation it holds at once. `NO_COLOR=1` turns off colors and animation, and `TWYN_REDUCED_MOTION=1` calms the animated background.

## Problems

If Twyn crashes, it tries to save a problem report to your Desktop and copy it to the clipboard. You can also create one from Settings → Help → Problem report on desktop, or with `twyn report`. Reports include versions, hardware and recent logs. Check for personal details before sharing.

Settings → Help → Send feedback opens a new GitHub issue with the version filled in. Bug reports and ideas are welcome at https://github.com/realvitali/twyn-desktop/issues.

## Uninstall

On desktop, Settings → Help → Factory reset Twyn erases your chats, Me page, twyns and downloaded models. Then remove the program: on Windows through Settings → Apps (the desktop app) or by deleting the file (the terminal app), on a Mac by moving Twyn to the Trash, and on Linux by deleting the AppImage or file (or `sudo apt remove twyn` for the .deb). You can also delete the folder listed above.

## Models and licenses

Twyn's own code is under the MIT license (see `LICENSE`). The desktop app bundles [three.js](https://threejs.org) (MIT, `desktop/ui/vendor/three/LICENSE`) the [Inter Tight](https://github.com/rsms/inter) font (SIL Open Font License, `desktop/ui/INTER-TIGHT-LICENSE.txt`) and its own sound effects, made with [ElevenLabs](https://elevenlabs.io); the AI engine is [llama.cpp](https://github.com/ggml-org/llama.cpp) (MIT), downloaded on first use. Each model has its own license, shown on its Hugging Face page. Most are Apache-2.0, and some, like Liquid's LFM models, have their own terms.

The model catalog lives in `models.json`. `scripts/catalog.py` adds and checks entries: it only accepts GGUF files from trusted publishers, pins each one to an exact version and checksum, and refuses anything Hugging Face's scan flags.

## Releasing

Set the new version in `Cargo.toml` (`[workspace.package]`), add its notes to the top of `CHANGELOG.md`, and push a tag like `v0.0.3-alpha`. The release workflow builds both apps for every system, signs them with the release key (kept as the `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` repository secrets) and leaves a draft release. Publishing the draft is what makes Twyn offer the update to everyone.

## Contributing

Open **Support Twyn** at the bottom of desktop Settings to star or share the project.

Issues and pull requests are welcome. Before sending a change, run:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```
