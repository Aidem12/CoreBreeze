# CoreBreeze

Fan control for HP Victus 16 laptops on Windows, without OMEN Gaming Hub.

It keeps the performance profile and the fan mode you pick, holds the temperature with a steady fan speed instead of sudden jumps, and gives the fans back to the BIOS when the laptop sleeps.

![CoreBreeze window](/img/screen.jpeg)

CoreBreeze is a modified version of [fanControl](https://github.com/Giacomix02/fanControl) by Giacomix02. See [Credits](#credits).

## Installation

Download the installer from the [releases page](https://github.com/Aidem12/CoreBreeze/releases/latest) and open it. Windows may warn that the publisher is unknown, because the installer is not signed. The app asks for administrator rights: the HP BIOS only answers to administrators.

**Coming from fanControl 3.x**: quit fanControl, install CoreBreeze and open it. It keeps your profiles and settings and, if fanControl started with Windows, CoreBreeze does it from then on. Then you can uninstall fanControl, but do **not** tick the option to delete the application data: both use the same folder, so that would delete your profiles.

| Problem | Solution |
| --- | --- |
| The app closes as soon as it opens | Check that [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) is installed |
| Opening CoreBreeze shows fanControl | fanControl is still running: quit it from its tray icon |
| Does it work on Linux? | No, it uses Windows PowerShell to talk to the BIOS |

## Features

**Fan control**
* **Auto**: the BIOS fan curve controls the fans. Some curves barely react to heat: on the Victus 16-d1xxx, *Quiet* stays at about 2400 RPM even at 88 °C. So if the CPU or the GPU stays at 78 °C or more for 20 seconds and the BIOS keeps the fans under 3000 RPM, the app raises them gradually, never below the speed they had. After a minute at 66 °C or less the BIOS gets them back. The line at the top says *Auto · protection* meanwhile.
* **Manual**: each fan (CPU and GPU) gets its own speed, from 1000 to 6000 RPM in steps of 100 RPM. The presets (Quiet, Default, Performance, Extreme) are the profiles of earlier versions; they fill in the sliders and *Apply speeds* sends them.
* **Temperature**: you set a range (where cooling starts and the limit) and the lowest and top speeds. Instead of following a fixed curve, the app finds a speed that holds the temperature inside the range (from about two thirds of the way up to 3 °C below the limit) and stays there, so the fans do not go up and down with every burst of load. They slow down when the last minute was cool, or after 45 seconds if the temperature drops a lot. And when the last minute stayed more than 5 °C below the limit, they go down one step, wait for the temperature to settle and try again, so the speed of a hot moment does not stay for the rest of the game; if it gets hot again soon after, twice in a row, they wait five minutes before trying again. When a game starts on an idle laptop they do not wait: at least 2000 RPM from 60 °C (or from the start, if it is higher) and 3000 RPM at the limit. The GPU fan runs at 80 % of the CPU fan or faster, because both cool the same heatsink. Above the limit the speed opens gradually from your top speed to full speed over 8 °C. The CPU fan follows the CPU temperature and the GPU fan the GPU temperature (or both follow the CPU). Each profile remembers the speed it found and starts from it next time. With very heavy loads the fans alone may not be enough to stay under the limit.
* **Max fan** switch: the BIOS max fan speed.

**Performance profile**: the HP thermal profile, as in Omen Gaming Hub: Quiet (silent, low power), Balanced (HP default) and Performance (higher power limits). Quiet was called Eco up to version 3.4. *Eco* is the one of Omen Gaming Hub (the Balanced profile of the BIOS), meant to be used with the 60 Hz limit. The performance profile sets the power limits of the CPU and GPU, and the BIOS fan curve that **Auto** uses. Manual and Temperature override that fan curve and stay in use when you change the performance profile, while the power limits still apply: for example, Performance + Temperature gives full power and keeps the chips under your limit.

**Screen and games**: at *60 Hz*, games are limited to 60 FPS (the *Max Frame Rate* of the NVIDIA driver) and the main screen goes down to 60 Hz, which leaves the laptop cooler with any performance profile. The other option leaves both as they were. The limit is saved in each profile and undone when the app closes; if the app was killed, the next time it opens. A game that was already open may need a restart. Without an NVIDIA GPU only the screen changes.

**CPU turbo**: off with every performance profile, Performance included, unless you turn it *On*. Without it the CPU stays near its base speed, which leaves it much cooler and takes some peak speed away; the GPU keeps its power. It is switched in the Windows power plan, saved in each profile, and goes back to what it was when the app closes; if the app was killed, the next time it opens.

**Default profile** (blue): always there and always first. While it is selected, every change is saved in it by itself, with no need to press *Update*. It is used when no other profile is picked, and *Reset startup setting* puts it back to Auto.

**What is on**: the line at the top of the window always says the performance profile and the fan mode in use (with its speeds or range). It comes from the part of the app that talks to the BIOS, not from the last click. The smaller line below it shows the last event.

**My profiles**: save the current performance profile and fan settings under a name ("Desktop", "Gaming"...) and switch between them with one click. The selected profile stays selected while you change things: it shows a dot (•) when the settings on screen differ from what it saved. *Update* saves into it what is on screen (performance profile, fan mode, the Manual speeds and the Temperature settings, applied or not). Without *Update*, the profile keeps what it had: picking it again, or restarting the app, loads the saved settings.

**Sleep**: when the laptop goes to sleep, the BIOS gets the fans, because Windows pauses the app. A few seconds after waking up, the app applies the performance profile and the fan mode again.

**Tray icon**: minimizing the window hides it in the notification area. Hover the icon to see the selected profile and what it runs; click it to open the window again. Right-click for *Open CoreBreeze* and *Quit* (Quit gives the fans back to the BIOS).

**Start with Windows**: the switch at the top adds a scheduled task that opens CoreBreeze hidden in the tray when you sign in, with administrator rights and no UAC prompt (it also runs on battery). Opening CoreBreeze again while it runs just shows the window that is already open.

**Monitoring**: each gauge shows a fan's speed and its chip's temperature; the charts show temperature and load for the last 3 minutes. The CPU temperature is the hottest ACPI thermal zone (it updates about every 16 seconds); GPU temperature and load come from `nvidia-smi`, every 2 seconds while the GPU is in use and every 20 seconds while it is idle, so that reading it does not keep it awake. The GHz are the speed of the fastest CPU core in use, turbo included, over the last seconds. The log at the bottom shows every command sent to the BIOS and its answer. A copy goes to a file (*Log file* shows it in its folder) with a reading of temperatures, load and fan speeds every 10 seconds, and every 2 seconds during the 2 minutes after waking up. It keeps up to about 4 MB, stays on your computer and is not sent anywhere.

The BIOS drops a fixed speed after 2 minutes, so the app sends it again every 60 seconds. Auto, and closing the app, hand the fans back to the BIOS (fan level 0, as the Linux `hp-wmi` driver does) and then apply the performance profile picked in the app again, so its own fan curve takes over. A fan level of 0 does not stop the fans, so the app never sends speeds under 1000 RPM.

The fan and power commands are the ones the Linux `hp-wmi` driver uses for the Victus 16-d and 16-e (boards 88EE, 88F8, 8A25, 8A26). The app asks for administrator rights once at launch, because the HP BIOS WMI interface only answers to administrators.

## Compatibility

Developed and used on an HP Victus 16-d1xxx (board 8A26, i7-12700H). The commands are the ones for the Victus 16-d and 16-e; other models are not guaranteed to work. There are [reports from other users](https://github.com/GeographicCone/OmenHwCtl/issues/1) about the BIOS interface.

Changing how a laptop cools itself is at your own risk. The app comes with no warranty.

## Build from source

You need [Node.js](https://nodejs.org/), [Rust](https://www.rust-lang.org/tools/install) and the [Tauri v1 prerequisites](https://v1.tauri.app/v1/guides/getting-started/prerequisites) for Windows.

```
npm install
npm run tauri build
```

The installers are left in `src-tauri/target/release/bundle`. For development, run `npm run tauri dev` from a terminal opened as administrator. The tests of the fan algorithm and the log run with `cargo test` inside `src-tauri`, also as administrator.

## Credits

* **[fanControl](https://github.com/Giacomix02/fanControl)** by Giacomix02 (GPL-3.0): the original app this one is built on. Its history is kept in this repository.
* **[OmenHwCtl](https://github.com/GeographicCone/OmenHwCtl)** by GeographicCone: the PowerShell interface to the HP BIOS. Version 2023-08-22 is included in `src-tauri/omen-hub-but-better`, and `FanService.ps1` makes its BIOS calls the same way.
* **[hp-wmi](https://github.com/torvalds/linux/blob/master/drivers/platform/x86/hp/hp-wmi.c)**, the Linux driver: the fan and performance profile codes for the Victus 16.
* **[CoreSense](https://github.com/Aidem12/CoreSense)** by Aidem12: the slow, steady control that the Temperature mode is based on.
* **[Tauri](https://tauri.app/)** and **[Dexie](https://dexie.org/)**.

### What changed since fanControl 2.2

Modified by Aidem12 in December 2026: a speed for each fan in RPM, the Temperature mode, performance profiles, saved profiles, tray icon, start with Windows, monitoring, sleep handling, log file and a new interface. The [releases](https://github.com/Aidem12/CoreBreeze/releases) and the commit history have the details.

## License

[GPL-3.0](LICENSE), like the original fanControl. OmenHwCtl belongs to its author.

This project is not affiliated with or endorsed by HP. HP, OMEN and Victus are trademarks of HP Inc.
