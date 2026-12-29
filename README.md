# Fallout New Vegas PS Vita edition

Play **Fallout: New Vegas** on a PS Vita, using your own PC copy. Unofficial and open source. No game files included.

**[Download version 0.9](https://github.com/LeZergan/Fallout-New-Vegas-Vita/releases/latest)**

## Speed

Measured on a real Vita at 960x544, normal clocks, locked to 30 fps.

| Where | Average fps | Lowest second |
|---|---|---|
| Wasteland and towns | 30 | 29.5 |
| Strip, Freeside, casinos, vaults | 30 | 29.5 |
| Normal fights | 30 | 30 |
| Hoover Dam battle | 29.7 | 27.5 |
| 30 people fighting at once | 29.1 | 25.5 |

## What was tested

On a real Vita, by test scripts:

- All four endings, from the start of their story to the credits
- About 40 side quests, and Boone, Cass, Veronica, Raul, Arcade and ED-E
- Fighting, V.A.T.S., trading, hacking, casino games, saving and loading

**Not tested yet:** a full playthrough by hand, the add-ons' stories, putting the Vita to sleep while playing, and this version under GameOS. Mods have had little testing.

## You need

- A PS Vita or PlayStation TV with HENkaku or Enso, and **Enable Unsafe Homebrew** turned on
- Fallout: New Vegas for PC, any shop and language, with or without add-ons
- A Windows PC with 14 GB free, and 7 GB free on the Vita
- Recommended Vita plugins: `DMR.skprx` and `CapUnlocker.skprx`

## Install

1. **Cook:** put `Fallout-New-Vegas-Cooker.exe` in an empty folder, start it and press **Cook**. Takes 10 to 20 minutes. If Windows warns you, press **More info**, then **Run anyway**.
2. **Copy:** open VitaShell on the Vita, press **SELECT** and connect USB. Press **Copy to the Vita** in the cooker, or drag the folder `fnv` into `ux0:data` yourself.
3. **Install:** copy `Fallout-New-Vegas.vpk` to the Vita, open it in VitaShell and press **X**. Then start the game.

If the game asks about GameOS, **No** plays normally. Tick **Sharper textures** in the cooker only for GameOS.

**Update:** install the new `.vpk` over the old one, run the new cooker in the same folder, and copy again. Saves stay.

## Controls

| Button | Does |
|---|---|
| Circle | Pip-Boy, hold for the light |
| Cross | Use, talk, search |
| Square / Triangle | Reload / jump |
| L / R | Aim or block / attack |
| D-pad up / left / down | Quick-select / change ammo / sneak |
| Tap the rear pad | V.A.T.S. |

## Mods and PC saves

- **Mods:** drop them on the cooker's window and press **Cook**. Copy the new `mods` folder into `ux0:data/fnv`, then turn them on under **MODS** in the main menu. Mods that need NVSE or ENB do not work.
- **PC saves:** put the `.fos` file in `ux0:data/fnv/import`, then choose **IMPORT** in the main menu.

## Problems

- **"Error DATA-1":** the folder `ux0:data/fnv` is missing or incomplete. Copy it again.
- **The `.vpk` does not install:** turn on **Enable Unsafe Homebrew** in HENkaku Settings.
- **Slower after many starts:** restart the Vita.

Never share the `fnv` folder: it is made from your game.

## Build it

Needs Rust nightly with `rust-src`, Python 3.11 and [VitaSDK](https://vitasdk.org/) (hard-float).

```powershell
git clone --recurse-submodules https://github.com/LeZergan/Fallout-New-Vegas-Vita.git
cd Fallout-New-Vegas-Vita
python newvitas/tools/build_vpk.py --sdk C:\path\to\vitasdk
powershell -File newvitas/package-cooker.ps1
```

## Credits

Built on [New Vitas](https://github.com/elpepi21/NVForever-NewVitas) by `elpepi21` and [NVForever](https://github.com/LootJunkieAzza/NVForever) by `LootJunkieAzza` and contributors, with [vitaGL](https://github.com/Rinnegatamante/vitaGL), [VitaSDK](https://vitasdk.org/) and the [GameOS SDK](https://github.com/shoui520/PSP2-GameOS). A public decompilation of the game served as reference.

[GPL-3.0-or-later](LICENSE). Not affiliated with Bethesda, ZeniMax, Microsoft, Obsidian or Sony. *Fallout* is a trademark of its owner.
