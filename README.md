# INSTALLATION
You can download the latest release for **Windows** in the [release page](https://github.com/Giacomix02/fanControl/releases/)

## Known issues
| Problem  | Solution | More infos|
| -------- | ------- |-------|
| The application closes as soon as I launch it  | Check if you have installed WebView2   | Full issue [here](https://github.com/Giacomix02/fanControl/issues/1)|
| How can i use it for linux? | You can't because the app use windows powershell to execute commands | Full issue [here](https://github.com/Giacomix02/fanControl/issues/2) |
 

# APP OVERVIEW
![](/img/screen.jpeg)

# FEATURES
**Fan control**
* **Auto**: the BIOS fan curve controls the fans.
* **Manual**: each fan (CPU and GPU) gets its own speed, from 1000 to 6000 RPM in steps of 100 RPM. The presets (Quiet, Default, Performance, Extreme) are the profiles of earlier versions; they fill in the sliders and *Apply speeds* sends them.
* **Temperature**: you set a temperature limit. Up to 20 °C below it the fans run at the lowest speed you chose; from there the speed rises with the temperature, reaching your top speed at the limit, and full speed above it. The CPU fan follows the CPU temperature and the GPU fan the GPU temperature (or both follow the CPU). Speeds rise at once and fall by at most 200 RPM every 2 seconds.
* **Max fan** switch: the BIOS max fan speed.

**Performance profile**: the HP thermal profile, as in Omen Gaming Hub: Eco (quiet, low power), Balanced (HP default) and Performance (higher power limits). It sets the power limits of the CPU and GPU, and the BIOS fan curve that **Auto** uses. Manual and Temperature override that fan curve, while the power limits still apply: for example, Performance + Temperature gives full power and keeps the chips under your limit.

**Default profile** (blue): always there and always first. While it is selected, every change is saved in it by itself, with no need to press *Update*. It is used when no other profile is picked, and *Reset startup setting* puts it back to Auto.

**My profiles**: save the current performance profile and fan settings under a name ("Desktop", "Gaming"...) and switch between them with one click. The selected profile stays selected while you change things: it shows a dot (•) when the settings on screen differ from what it saved. *Update* saves into it what is on screen (performance profile, fan mode, the Manual speeds and the Temperature settings, applied or not). Without *Update*, the profile keeps what it had: picking it again, or restarting the app, loads the saved settings.

**Tray icon**: minimizing the window hides it in the notification area. Hover the icon to see the selected profile and what it runs; click it to open the window again. Right-click for *Open fanControl* and *Quit* (Quit gives the fans back to the BIOS).

**Start with Windows**: the switch at the top adds a scheduled task that opens fanControl hidden in the tray when you sign in, with administrator rights and no UAC prompt (it also runs on battery). Opening fanControl again while it runs just shows the window that is already open.

**Monitoring**: each gauge shows a fan's speed and its chip's temperature; the charts show temperature and load for the last 3 minutes. The CPU temperature is the hottest ACPI thermal zone (it updates about every 10 seconds); GPU temperature and load come from `nvidia-smi`. The log at the bottom shows every command sent to the BIOS and its answer.

The BIOS drops a fixed speed after 2 minutes, so the app sends it again every 60 seconds. Auto, and closing the app, hand the fans back to the BIOS (fan level 0, as the Linux `hp-wmi` driver does). A fan level of 0 does not stop the fans, so the app never sends speeds under 1000 RPM.

The fan and power commands are the ones the Linux `hp-wmi` driver uses for the Victus 16-d and 16-e (boards 88EE, 88F8, 8A25, 8A26). The app asks for administrator rights once at launch, because the HP BIOS WMI interface only answers to administrators.

# COMPATIBILITY

I cannot guarantee compatibility for all victus laptop

# Tested pc:
* Hp Victus 16 (It's my pc)
* [Other user reports](https://github.com/GeographicCone/OmenHwCtl/issues/1)

# Credits for BIOS interface
This program is based by https://github.com/GeographicCone/OmenHwCtl repository

This repository provides a direct "link" to bios via powershell commands

# OmenHwCtl Version

Version: 2023-08-22
