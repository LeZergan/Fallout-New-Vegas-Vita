# New Vitas

An open-source, clean-room port of **Fallout: New Vegas** for the **PlayStation Vita**, built on top of [NVForever](https://github.com/LootJunkieAzza/NVForever)'s format and game-simulation crates with a custom Vita engine and renderer written from scratch in Rust (`vitaGL` / GXM).

Like NVForever, it runs on the data files from *your own copy* of the game (Steam, GOG, or Epic Games; base game plus optional DLCs). It ships no Bethesda content and contains no Bethesda or Gamebryo code.

New Vitas is not affiliated with or endorsed by Bethesda Softworks, ZeniMax Media, Microsoft, Obsidian Entertainment, or Sony Interactive Entertainment. See [LICENSE](LICENSE) and [nvforever/LEGAL.md](nvforever/LEGAL.md).

## What's in the Vita port

The goal is to get as close to 1:1 *New Vegas* as the handheld allows, while feeling native on the Vita instead of like a cramped PC port:

- **Full game simulation:** quests, scripts, dialogue with voices and lip-sync, S.P.E.C.I.A.L., skills, perks, traits, FaceGen character creation (using the Vita's native on-screen keyboard to type your name), V.A.T.S., ranged and melee combat (iron sights, ammo swapping, weapon mods, condition/repair, DT/DR, frontal melee blocking, crippled limbs, dismemberment and ragdolls), stealth and crime, lockpicking, terminal hacking, crafting, barter, Caravan, casino tables, companions, radio stations, weather and hardcore mode.
- **Front touchscreen everywhere:** you can play menus almost entirely by touch — Pip-Boy tabs, sub-pages, items, dropping/hotkeying gear, fast travel on the map, radio stations, dialogue choices, loot and barter lists, category headers, crafting recipes, repair services, level-up points, the sleep/wait slider, pause/settings/saves, terminal entries, hacking dump words, lockpicking, Caravan cards, and radial wheels. Out in the world, holding your finger on loose objects or ragdoll bodies lets you grab, carry, and throw them.
- **Rear touchpad & gyro aiming:** a quick single-finger tap on the back touchpad opens **V.A.T.S.** (filtered so just resting your fingers on the back of the Vita won't trigger it by accident), and you can use the motion sensor / gyroscope for fine aiming while looking down sights (`L`), adjustable in Settings.
- **Vita button layout:**
  - Short press **Circle** opens the Pip-Boy; holding **Circle** toggles the Pip-Boy light.
  - **D-Pad Up** opens an 8-slot quick-select wheel (bind weapons or aid with **START** in the Pip-Boy, then pick with the stick, D-pad, or touch).
  - **D-Pad Left** swaps ammo types; **D-Pad Down** toggles sneak.
  - **L** aims down sights with guns, or raises your guard to block frontal hits with melee weapons and fists.
  - **Triangle** jumps in the world, or drops the selected item in the Pip-Boy.

## Performance & Vita setup

Fitting *New Vegas* onto a 2011 handheld takes some heavy lifting. On PC, a tool pre-cooks your game's meshes, textures, navmeshes, sounds, and quest state into formats the Vita can stream fast across all 4 CPU cores without blowing through RAM.

- **Target:** **30 FPS** at native `960×544`, streaming a `3×3` grid of exterior cells around the player plus `20×20` cells of distant LOD.
- **Memory:** uses Vita extra-RAM mode (`DMR.skprx`, up to ~`381 MiB` main RAM) alongside a strict `38 MiB` LRU VRAM texture cache so the Mojave, NPCs, audio, and `game.snap` quest state all fit together without crashing on cell transitions.
- **Clocks:** the game sets the highest clocks an app may set itself (CPU `444`, bus `222`, GPU `222`, crossbar `166 MHz`); the system puts its own back when the game closes. No overclocking plugin is needed. An empty file `ux0:data/newvitas/stock-clocks.txt` keeps the system's clocks. `CapUnlocker.skprx`, which opens the 4th core for background streaming and audio, is strongly recommended.

## Install

### 1. Prepare your PS Vita
- HENkaku / Enso with **Enable Unsafe Homebrew** turned on in HENkaku Settings.
- `ur0:data/libshacccg.suprx` installed (required by `vitaGL` for shader compilation, e.g. via ShaRKBR33D or PIB Configuration).
- Recommended kernel plugins under `*KERNEL` in `ur0:tai/config.txt`:
  - `DMR.skprx` (unlocks extra main RAM needed for full world + quest state)
  - `CapUnlocker.skprx` (lets worker and audio threads use the 4th CPU core)
- Optional: [GameOS](https://github.com/shoui520/PSP2-GameOS), which restarts the console for one app alone, with more memory and locked top clocks. When it is installed and active, the game asks at each start whether to restart into it; *No* plays on the normal system. Inside it, quitting the game brings the console back to the normal system, and names are typed on the game's own keyboard. The two plugins above are not needed there. Same `.vpk`, same saves. (Not tried on a console yet.)

### 2. Cook your game files on PC
1. Install your own copy of *Fallout: New Vegas* on Windows (Steam, GOG, or Epic Games; DLCs are detected and included automatically if you have them).
2. Unpack `newvitas-cooker` **outside** the game folder and double-click `nvv-cooker.exe`. If it doesn't find your install, drop the game's folder onto its icon (it remembers it).
3. Want mods? Put them, just as downloaded, in the `mods` folder next to it, and run it again (see [Mods](#mods)).

Cooking needs around **14 GB** of free space while working (the finished folder is about **5 GB** for the base game). If you close it partway through, run it again: it goes on from where it stopped, and later runs only do what changed. Your PC game folder is only read, never modified. `nvv-cooker.exe --help` lists the options.

### 3. Copy to the Vita & play
1. With the Vita connected through VitaShell's USB (SELECT), the cooker offers to copy everything itself, and only what changed. By hand (FTP), copy the generated `cooked` folder (without `_work`) to:
   ```text
   ux0:data/newvitas/cooked
   ```
2. Install `newvitas.vpk` through VitaShell and launch **New Vitas**.

The memory card has to be the one the Vita sees as `ux0:` (an SD2Vita card mounted as `ux0:` works). If the game finds no cooked data it says so and closes.

The base game is what is tested today; the story DLCs are cooked when you have them but have not been played through yet.

Settings, saves, and `log.txt` all live under `ux0:data/newvitas/`. Never share cooked folders — they are built from your own copy of the game for personal use.

## Mods & importing PC saves

### Mods
1. Put your mods in the `mods` folder next to `nvv-cooker.exe`, just as you downloaded them: `.zip`, `.7z`, `.rar`, folders, or single `.esp`, `.esm` and `.bsa` files.
2. Double-click `nvv-cooker.exe`. It unpacks them, puts the plugins in load order, says what it leaves out and why, and cooks them over the game: only what they change is made, so it is far quicker and smaller than the game's own cook.
3. Copy them over (the cooker offers to; by hand: `profiles/Mods/cooked` to `ux0:data/newvitas/profiles/Mods/cooked`) and pick them in the **MODS** entry of the Vita's main menu. The plain game stays as it is, and each set of mods keeps its own saves.

`mods/order.txt` lists the mods: a later one wins over an earlier one, and a `-` before a name leaves that mod out. Mods dropped onto the cooker's icon make a set of their own. Mods already installed into the game's `Data` folder are found too (`--installed`).

**What works:** plugins (items, characters, places, quests), textures, models, sounds and music. **What cannot:** anything that needs NVSE, JIP or xNVSE, ENB, and the PC's `.xml` menus.

**Mods with an installer** (FOMOD): nothing to click. What the mod recommends is taken, and the choices are written next to it as `<mod>.choices.txt`; mark others with `[x]` and run the cooker again. Archives that hold several versions without an installer have to be unpacked first, and the version you want put in the `mods` folder.

**Experimental:** mods have had little testing in play so far.

### Bringing over a PC save (`.fos`)
Drop any vanilla/DLC PC `.fos` save (and its `.nvse` co-save, if it has one) into `ux0:data/newvitas/import/` on your Vita — an **IMPORT** option will show up on the main menu to convert and load it right on the console. You can also convert saves on PC ahead of time:

```powershell
nvv-fosimport.exe "C:\Users\<you>\Documents\My Games\FalloutNV\Saves\Save 12.fos" cooked
```

Then copy the generated save slot folder into `ux0:data/newvitas/saves/`. Your original `.fos` file is only read.

## Building from source

```powershell
git clone --recurse-submodules --branch newvitas-source https://github.com/elpepi21/NVForever.git NewVitas
```

Needs [Rust](https://rustup.rs) and Python 3.11+.

### PC cooker & tools (Windows)
```powershell
cd newvitas
powershell -File package-cooker.ps1
```
Builds all host cooking binaries in release mode and bundles them with NVForever's format schemas into `newvitas/dist/newvitas-cooker/`.

### PS Vita `.vpk` (Windows)
With a hard-float [VitaSDK](https://vitasdk.org/) and nightly Rust (`rust-src`), no WSL needed:

```powershell
python newvitas/tools/build_vpk.py --sdk C:\path\to\vitasdk
```
The package holds only New Vitas's own pictures (`newvitas/art`), the GPL and the licences of the libraries used. `--local-art` packs pictures of your own from `newvitas/static/sce_sys` instead; do not share a package with art you do not own.

### PS Vita `.vpk` (Linux, WSL)
The same script, through `newvitas/build-vpk.sh` (it takes the VitaSDK from `vita-env.sh` or `$VITASDK`). Both write `newvitas/out/newvitas.vpk`, plus `newvitas/out/newvitas.unstripped.elf` with debug line tables for `arm-vita-eabi-addr2line` on crash dumps. A build with test features (`--features devscript`) is `newvitas-lab.vpk`: never share that one.

## Bugs & logs

Crash dumps and runtime logs on the Vita are written to `ux0:data/newvitas/log.txt` (and `ux0:data/` `.psp2dmp` dumps). Never attach copyrighted game files or cooked assets when reporting issues.

## Credits & Licence

- **[NVForever](https://github.com/LootJunkieAzza/NVForever)** (`LootJunkieAzza` and contributors) — clean-room *Fallout: New Vegas* format parsers, world/combat rules, AI, and script/quest simulation crates that power the game layer.
- **[VitaSDK](https://vitasdk.org/)** and **[vitaGL](https://github.com/Rinnegatamante/vitaGL)** (`Rinnegatamante`) — PS Vita toolchain and OpenGL/GXM driver.

Licensed under **GPL-3.0-or-later**; see [LICENSE](LICENSE) and [nvforever/LEGAL.md](nvforever/LEGAL.md).
