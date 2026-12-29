# Fallout New Vegas PS Vita edition

Play **Fallout: New Vegas** on a PS Vita, using your own PC copy. Unofficial and open source. No game files included.

**[Download version 0.9](https://github.com/LeZergan/Fallout-New-Vegas-Vita/releases/latest)**

**This release is not perfect.** It is an early version, and some things do not look, sound or behave exactly as on PC. Expect some bugs, save often, and please [report what you find](https://github.com/LeZergan/Fallout-New-Vegas-Vita/issues/new/choose).

**Known issues**
- The intro cutscene is partly messed up visually.
- Some visuals pop in and out, both far away and close up.

## Speed

Measured on a real Vita at 960x544, CPU 444 MHz and GPU 222 MHz (the game sets these itself). The game is locked to 30 fps, which measures as 29.97. These are from the test builds just before 0.9, not the final file.

| Where | Average fps | Lowest second |
|---|---|---|
| Goodsprings, Jacobstown | 29.97 | 30.0 |
| Primm, Novac | 29.97 | 29.5 |
| Primm at night | 29.93 | 29.5 |
| Open wasteland, slowest of 3 places | 29.96 | 29.5 |
| Strip and Freeside, day and night | 29.97 | 30.0 |
| Tops, Gomorrah, Ultra-Luxe, Lucky 38 | 29.97 | 30.0 |
| Normal fight | 29.97 | 30.0 |
| Hoover Dam battle | 29.74 | 27.5 |
| 30 people fighting at once | 29.12 | 25.5 |

First start to the main menu: 25 s. Continue: 3 s. Fast travel: 2.2 to 6.0 s.

## What was tested

On a real Vita, by scripts that jump from place to place, on test builds just before 0.9:

| What | Result |
|---|---|
| Endings | All 4 reached the credits. NCR, House and Legion had no failed step; Yes Man had 2 of 187 |
| Side quests | 36 run, 33 without a failed step |
| Companions | 6 run, 5 without a failed step (Arcade had 1 of 98) |
| Interiors | 83 visited: 82 at 29.97 fps, 1 at 29.89 |

The side quests with failed steps: Nothin' But a Hound Dog, Back in Your Own Backyard, Ant Misbehavin'.

**Not tested:** the full game has not been played through by hand. DLC content has not been tested, but it seems to load.

## You need

- A PS Vita or PlayStation TV with HENkaku or Enso, and **Enable Unsafe Homebrew** turned on
- Fallout: New Vegas for PC, any shop and language, with or without add-ons
- A Windows PC with 15 GB free, and 7 GB free on the Vita
- Recommended Vita plugins: `DMR.skprx` and `CapUnlocker.skprx`

## Install

1. **Start the cooker:** put `Fallout-New-Vegas-Cooker.exe` in an empty folder outside the game's folder and start it. If Windows warns you, press **More info**, then **Run anyway**.
2. **Choose your game:** the cooker asks where your game is. Pick the folder with `FalloutNV.exe` in it, or press **Find it for me** and choose from the copies it finds. It may not find every copy; then pick the folder yourself.
3. **Cook:** press **Cook**. It took 12 to 20 minutes on our PC. Your game is only read, never changed.
4. **Copy:** open VitaShell on the Vita, press **SELECT** and connect USB. Press **Copy to the Vita** in the cooker, or drag the folder `fnv` into `ux0:data` yourself.
5. **Install:** copy `Fallout-New-Vegas.vpk` to the Vita, open it in VitaShell and press **X**. Then start the game.

If the game asks about GameOS, **No** plays normally. Tick **Sharper textures** in the cooker only for GameOS.

**Saves** are on the Vita in `ux0:data/fnv/saves`. Back them up before you delete `fnv`.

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

- **Add mods:** press **Add mods** in the cooker, or drop the downloaded files (`.zip`, `.7z`, `.rar`) on its window. Then press **Cook the mods**. The game itself is not cooked again.
- **Two folders:** `mods` beside the cooker holds what you downloaded. The cooker turns that into `fnv\mods`, and only that one goes to the Vita, into `ux0:data/fnv/mods`.
- **On the Vita:** turn them on under **MODS** in the main menu.
- **Order:** where two mods change the same thing, the lower one in the list wins.
- **Left out:** click a mod in the list to see why. Mods that need NVSE or ENB do not work.
- **PC saves:** put the `.fos` file in `ux0:data/fnv/import`, then choose **IMPORT** in the main menu.

## Problems

- **The cooker does not find the game:** choose its folder yourself, see step 2 above.
- **"Error DATA-1":** the folder `ux0:data/fnv` is missing or incomplete. Copy it again.
- **The `.vpk` does not install:** turn on **Enable Unsafe Homebrew** in HENkaku Settings.
- **Slower after many starts:** restart the Vita.

Something else? **[Report it here](https://github.com/LeZergan/Fallout-New-Vegas-Vita/issues/new/choose)**. Say where it happened and add a screenshot if you can.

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

The picture on the cooker is Vault Boy. It belongs to Bethesda and is not covered by this project's licence.

[GPL-3.0-or-later](LICENSE). Not affiliated with Bethesda, ZeniMax, Microsoft, Obsidian or Sony. *Fallout* is a trademark of its owner.
