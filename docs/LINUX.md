# Twyn on Linux

Pick the line that matches your computer. Not sure? Open a terminal and run `uname -m`:
`x86_64` is a regular PC or laptop, `aarch64` is an ARM computer (like a Raspberry Pi).

## Regular PC or laptop (x86_64)

| Your Linux | Download | Then |
| --- | --- | --- |
| Ubuntu, Linux Mint, Pop!_OS, Debian, elementary, Zorin | **[Twyn-Linux.deb](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Linux.deb)** | Double-click it to install, then open Twyn from your apps menu. |
| Fedora, Arch, Manjaro, openSUSE, anything else | **[Twyn-Linux.AppImage](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Linux.AppImage)** | Right-click it → Properties → allow it to run as a program (or run `chmod +x Twyn-Linux.AppImage`), then double-click it. |

The AppImage works on almost any Linux and updates itself. If you're unsure, take the AppImage.

## ARM computer (aarch64)

The desktop app isn't built for ARM yet. The terminal app is:
**[Twyn-Terminal-Linux-arm64](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Terminal-Linux-arm64)**.
Run `chmod +x Twyn-Terminal-Linux-arm64`, then `./Twyn-Terminal-Linux-arm64`.

## Prefer the terminal?

On a regular PC: **[Twyn-Terminal-Linux-x86_64](https://github.com/realvitali/twyn-desktop/releases/latest/download/Twyn-Terminal-Linux-x86_64)**.
Run `chmod +x Twyn-Terminal-Linux-x86_64`, then `./Twyn-Terminal-Linux-x86_64`.

Something not working? [Open an issue](https://github.com/realvitali/twyn-desktop/issues) and say which Linux you're on.
