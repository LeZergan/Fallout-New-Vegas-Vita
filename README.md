# Fallout New Vegas PS Vita edition

An unofficial, open-source engine that plays **Fallout: New Vegas** on a real **PlayStation Vita**, from *your own copy* of the PC game. Written in Rust, with its own renderer for the Vita.

**Version 0.9.0**, an early release. No game files are included, and none may be shared here.

**Contents:** [What works](#what-works) · [Speed](#speed) · [What you need](#what-you-need) · [Install](#install) · [Controls](#controls) · [Mods and PC saves](#mods--importing-pc-saves) · [Known limits](#known-limits) · [Build it yourself](#build-it-yourself) · [Where things are](#where-things-are) · [Credits](#credits-and-licence)

## What works

- **Story:** all four endings (NCR, Legion, Mr. House, Yes Man) run from the start of their story to the credits.
- **Quests and companions:** about forty side quests, and Boone, Cass, Veronica, Raul, Arcade and ED-E.
- **Fighting:** V.A.T.S., guns, melee, explosives, limb damage, ragdolls and looting.
- **The rest of the game:** voices with lip movement, perks and levels, crafting, trading, lockpicking, hacking, casino games, Caravan, radio, weather and hardcore mode.
- **Made for the Vita:** touch works in the menus, the rear pad opens V.A.T.S., and the gyro can help with aiming.
- **Any PC copy:** the cooker takes any shop's version in any language, with or without add-ons.

The endings, quests and companions were checked on a real Vita by test scripts. Nobody has played it by hand from the first minute to the last yet.

## Speed

Measured on a real Vita at 960x544 with its normal clocks, by what the screen showed. The screen is locked at 30 pictures a second (29.97 is the most it shows).

| Where | Average | Lowest second |
|---|---|---|
| Wasteland, Goodsprings, Primm, Novac, Jacobstown | 29.96 or more | 29.5 |
| Strip, Freeside, casinos, vault, by day and by night | 29.93 or more | 29.5 |
| Normal fights | 29.97 | 30 |
| Ending slides and credits | 29.96 | 30 |
| Hoover Dam battle | 29.7 | 27.5 |
| Thirty people fighting at once | 29.1 | 25.5 |

## What you need

- A PS Vita or PlayStation TV with HENkaku or Enso, and **Enable Unsafe Homebrew** on in HENkaku Settings.
- `ur0:data/libshacccg.suprx` (made by ShaRKBR33D, for one).
- Recommended, under `*KERNEL` in `ur0:tai/config.txt`: `DMR.skprx` (more memory) and `CapUnlocker.skprx` (the fourth processor core).
- About 6 GB free on the memory card, and about 14 GB on the PC while cooking.
- Your own copy of Fallout: New Vegas for the PC.

## Install

1. **On the PC:** put `Fallout New Vegas Cooker.exe` into a folder of its own, outside the game's folder. Start it and press **Cook**. It finds your game, only reads it, and makes the folder `fnv`. This takes 10 to 20 minutes, and it goes on where it was if you stop it.
2. **Copy:** on the Vita open VitaShell, press SELECT and connect USB. Drag the folder `fnv` into `data` on the card (it becomes `ux0:data/fnv`).
3. **On the Vita:** install the `.vpk` with VitaShell. It asks whether to install, and then about extended permissions, as for most homebrew: answer both with X.
4. **Start the game.** Where GameOS is installed, it asks first whether to go there. No plays on the normal system.

**Updating:** install the new `.vpk` over the old one. Saves, settings and the cooked data stay.

A page with "Error DATA-1" means that `ux0:data/fnv` is missing or was not copied whole: copy it again.

Saves and settings are in `ux0:data/fnv/`. Never share the `fnv` folder: it is made from your game.

## Controls

- **Circle:** Pip-Boy. Hold it for the light.
- **D-pad:** up opens the quick-select wheel, left changes ammo, down sneaks.
- **L:** aim, or block with melee weapons. **R:** attack.
- **Square:** reload. **Triangle:** jump. **Cross:** use, talk, search.
- **Rear pad:** a quick tap opens V.A.T.S.

## Mods & importing PC saves

### Mods
1. Drop your mods onto the cooker's window, just as you downloaded them: `.zip`, `.7z`, `.rar`, folders, or single `.esp`, `.esm` and `.bsa` files.
2. Press **Cook the mods**. The game is not cooked again: only what the mods change is made, into `fnv/mods`. This takes from half a minute to a few minutes.
3. Copy only the folder `mods` to the Vita, into `ux0:data/fnv`, and turn the mods on or off in the **MODS** entry of the main menu. The plain game stays as it is, and each set of mods keeps its own saves.

`mods/order.txt` lists the mods: a later one wins over an earlier one, and a `-` before a name leaves that mod out. Mods already installed into the game's `Data` folder are found too (`--installed`).

**What works:** plugins (items, characters, places, quests), textures, models, sounds and music. **What cannot:** anything that needs NVSE, JIP or xNVSE, ENB, and the PC's `.xml` menus.

**Mods with an installer** (FOMOD): nothing to click. What the mod recommends is taken, and the choices are written next to it as `<mod>.choices.txt`; mark others with `[x]` and run the cooker again. Archives that hold several versions without an installer have to be unpacked first, and the version you want put in the `mods` folder.

**Experimental:** mods have had little testing in play so far.

### Bringing over a PC save (`.fos`)
Drop any vanilla/DLC PC `.fos` save (and its `.nvse` co-save, if it has one) into `ux0:data/fnv/import/` on your Vita — an **IMPORT** option will show up on the main menu to convert and load it right on the console. You can also convert saves on PC ahead of time:

```powershell
nvv-fosimport.exe "C:\Users\<you>\Documents\My Games\FalloutNV\Saves\Save 12.fos" cooked
```

Then copy the generated save slot folder into `ux0:data/fnv/saves/`. Your original `.fos` file is only read.

## Known limits

- The add-ons are cooked when your copy has them, but their stories have not been played through on the Vita.
- The largest fights can fall below 30 for a moment.
- Going back to the main menu starts the game again, which takes about ten seconds.
- After many starts in one day it can run a few frames slower. Restarting the Vita brings the speed back.
- Lamps in rooms that should go out by day stay lit, and a few quiet sounds are missing.
- Mods that need a script extender (xNVSE) or graphics injectors (ENB) do not work.

**Reporting a fault:** say where you were and what you did, with a picture if you can. Never add game files, cooked data or saves from others.

## Build it yourself

Needs [Rust](https://rustup.rs) nightly with `rust-src`, Python 3.11 or later, and a hard-float [VitaSDK](https://vitasdk.org/).

```powershell
git clone --recurse-submodules https://github.com/LeZergan/Fallout-New-Vegas-PS-Vita-edition.git
```

The `.vpk`, from the repository's folder (Windows; on Linux use `newvitas/build-vpk.sh`):

```powershell
python newvitas/tools/build_vpk.py --sdk C:\path\to\vitasdk
```

The cooker, from the `newvitas` folder:

```powershell
powershell -File package-cooker.ps1
```

A build with `--features devscript` is for tests only: do not share it.

## Where things are

| Place | What it is |
|---|---|
| `newvitas/src` | The game on the Vita |
| `newvitas/crates` | Renderer, game rules, physics and the cooker's tools |
| `newvitas/tools` | Build scripts |
| `newvitas/vitagl` | Changes to vitaGL |
| `nvforever` | The engine it builds on, kept on this repository's `engine` branch |

## Credits and licence

- **[the port](https://github.com/elpepi21/NVForever)** by `elpepi21`: the Vita port this edition is forked from.
- **[NVForever](https://github.com/LootJunkieAzza/NVForever)** by `LootJunkieAzza` and contributors: file formats, game rules and scripts.
- **[vitaGL](https://github.com/Rinnegatamante/vitaGL)** by `Rinnegatamante` and **[VitaSDK](https://vitasdk.org/)**.
- **[GameOS SDK](https://github.com/shoui520/PSP2-GameOS)** by `shoui520`.
- A public decompilation project of the game served as reference for how it behaves; comments in the code name the places.

Free software under **GPL-3.0-or-later**, see [LICENSE](LICENSE) and [nvforever/LEGAL.md](https://github.com/LeZergan/Fallout-New-Vegas-PS-Vita-edition/blob/engine/LEGAL.md).

Not made by, endorsed by or affiliated with Bethesda Softworks, ZeniMax Media, Microsoft, Obsidian Entertainment or Sony Interactive Entertainment. *Fallout* and *Fallout: New Vegas* are trademarks of their owners.
