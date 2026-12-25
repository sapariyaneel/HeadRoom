<div align="center">
  <img src="assets/headroom.png" width="96" alt="Headroom icon">
  <h1>Headroom</h1>
  <p><strong>Free up RAM on Windows in one click.</strong></p>
  <p>
    <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-333?style=flat-square" alt="Windows 10 and 11">
    <img src="https://img.shields.io/badge/Rust-333?style=flat-square&logo=rust" alt="Written in Rust">
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-333?style=flat-square" alt="License: GPL-3.0"></a>
  </p>
  <p>
    <a href="https://github.com/sapariyaneel/HeadRoom/releases/latest"><b>Download</b></a> ·
    <a href="#features">Features</a> ·
    <a href="#usage">Usage</a> ·
    <a href="https://github.com/sapariyaneel/HeadRoom/issues">Report a bug</a>
  </p>
</div>

## Features

- One-click optimize across 8 memory areas
- Auto optimize on a timer or when free memory runs low
- Tray icon with live memory usage
- Global hotkey and process exclusions
- Windows service mode and command line
- Single native exe, no runtime, no telemetry

## Install

Grab the [latest release](https://github.com/sapariyaneel/HeadRoom/releases/latest):

| File | Use |
|---|---|
| `Headroom-Setup-<version>.exe` | Installer (recommended) |
| `Headroom-Portable-<version>.exe` | Portable, no install, run from anywhere |

Needs Windows 10 or 11 (64-bit) and admin rights.

## Usage

| To | Do |
|---|---|
| Optimize | Click **Optimize**, press `Space`, or middle-click the tray icon |
| Optimize from anywhere | Turn on the hotkey (`Ctrl + Shift + M`) |
| Run silently | `Headroom.exe /WorkingSet /StandbyList` |
| Run as a service | `Headroom.exe /Install` |
| Reset settings | `Headroom.exe /Reset` |

## License

[GPL-3.0](LICENSE) © 2026 Neel Sapariya

## Developer

```
Developer: Neel Sapariya
GitHub:    github.com/sapariyaneel
Twitter/X: @sapariyaneel_
LinkedIn:  linkedin.com/in/neelsapariya
Portfolio: https://neelsapariya.in
```

<div align="center">
  <sub>Like it? <a href="https://github.com/sapariyaneel/HeadRoom">Star the repo</a>, it helps others find it.</sub>
</div>

---

###### Code signing policy

<sub>Free code signing provided by <a href="https://about.signpath.io">SignPath.io</a>, certificate by <a href="https://signpath.org">SignPath Foundation</a>.<br>
Committers, reviewers and approvers: <a href="https://github.com/sapariyaneel">Neel Sapariya</a><br>
Privacy: this program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.</sub>
