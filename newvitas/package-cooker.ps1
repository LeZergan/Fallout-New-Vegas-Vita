# Builds New Vitas's cooker and the tools it runs (Windows, release) and gathers them, with
# NVForever's schemas, in dist\newvitas-cooker\: the folder a player unzips and runs
# nvv-cooker.exe from. Nothing of the game goes in it (the tools read the player's own copy).
# Usage: powershell -File package-cooker.ps1 [-Out dist\newvitas-cooker]
param([string]$Out = "dist\newvitas-cooker")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

# Every tool the steps name (crates/nvv-cooker/src/steps.txt), and the cooker.
$bins = @(
    @("nvv-cooker", "nvv-cooker"),
    @("nvv-cook", "nvv-cook"), @("nvv-cook", "nvv-texpak"),
    @("nvv-actors", "nvv-actors"),
    @("nvv-dialogue", "nvv-dialogue"), @("nvv-dialogue", "nvv-gamesnap"), @("nvv-dialogue", "nvv-hostility"),
    @("nvv-dialogue", "nvv-lips"), @("nvv-dialogue", "nvv-loading"), @("nvv-dialogue", "nvv-navpieces"),
    @("nvv-dialogue", "nvv-radio"), @("nvv-dialogue", "nvv-voices"),
    @("nvv-dialogue", "nvv-fosimport"), @("nvv-dialogue", "nvv-cjkfont"),
    @("nvv-music", "nvv-music"), @("nvv-navcook", "nvv-navcook")
)
# The C runtime linked in (+crt-static): the tools run on a PC without the Visual C++
# Redistributable (2026-12-03: on another PC the cooker "did not open", VCRUNTIME140.dll
# missing). Given with --target, the flag reaches the tools only, not the build scripts and
# proc-macros, which are built for the host apart (target\release stays as it was).
$triple = "x86_64-pc-windows-msvc"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "-C target-feature=+crt-static"
$args = @("build", "--release", "--target", $triple)
foreach ($b in $bins) { $args += @("-p", $b[0], "--bin", $b[1]) }
& cargo @args
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
# The window over it: a workspace of its own.
& cargo build --release --target $triple --manifest-path crates\nvv-cooker-ui\Cargo.toml --target-dir $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" })
if ($LASTEXITCODE -ne 0) { throw "cargo build of the window failed" }
Remove-Item Env:\CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS

# Only a folder this script made before is replaced, and never one that holds a cook or mods.
if (Test-Path $Out) {
    if (-not (Test-Path "$Out\nvv-cooker.exe")) { throw "$Out is there and is not an earlier cooker folder" }
    foreach ($kept in "cooked", "cooked-mods", "mods", "profiles") { if (Test-Path "$Out\$kept") { throw "$Out holds '$kept': move it first" } }
    Remove-Item $Out -Recurse -Force
}
New-Item -ItemType Directory -Force $Out | Out-Null
# Built where CARGO_TARGET_DIR says (another drive when this one is full), else .\target.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
foreach ($b in $bins) {
    $exe = "$target\$triple\release\$($b[1]).exe"
    Copy-Item $exe $Out
    # None may need the Visual C++ runtime.
    $text = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes((Resolve-Path $exe)))
    if ($text -match "VCRUNTIME140") { throw "$($b[1]).exe still needs VCRUNTIME140.dll" }
}
$window = "$target\$triple\release\nvv-cooker-ui.exe"
if ([System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes((Resolve-Path $window))) -match "VCRUNTIME140") { throw "the window still needs VCRUNTIME140.dll" }
Copy-Item $window "$Out\New Vitas Cooker.exe"
# NVForever's schemas (GPL-3.0, its clean-room format descriptions), read by the tools.
New-Item -ItemType Directory -Force "$Out\schemas" | Out-Null
Copy-Item "..\nvforever\schemas\fnv" "$Out\schemas\fnv" -Recurse
Copy-Item "..\nvforever\schemas\nif" "$Out\schemas\nif" -Recurse
# The script functions' catalogue (schemas/script/functions.json), read next to schemas/fnv.
Copy-Item "..\nvforever\schemas\script" "$Out\schemas\script" -Recurse
# GPL-3.0 (New Vitas links NVForever, GPL-3.0): the licence's text goes with the tools.
if (Test-Path "LICENSE") { Copy-Item "LICENSE" $Out } else { Copy-Item "..\nvforever\LICENSE" "$Out\LICENSE.txt" }
@"
New Vitas cooker

Makes the data New Vitas needs on the PS Vita from YOUR OWN copy of Fallout: New Vegas
(Steam, GOG or Epic Games). Nothing of the game comes with New Vitas; the data you make is
for your own use only: do not share it. The tools need nothing else installed.

1. Double-click "New Vitas Cooker.exe" and press Cook. It finds the game by itself; if not,
   choose the game's folder. It shows how far it is, the speed and about how long is left.
   (nvv-cooker.exe is the same without a window of buttons.) The data goes to the "cooked" folder here. It needs about 14 GiB free while
   cooking (an estimate); what is left is about 5 GB, more with the add-ons. If it stops, run
   it again: it goes on from where it was, and later runs do only what changed.
   Mods: put them in the "mods" folder here, just as you downloaded them (.zip, .7z, .rar,
   folders, .esp, .esm, .bsa), and run it again. order.txt there has their order (the last one
   wins; a - before a name leaves it out). Each is cooked into a folder of its own in "cooked-mods" (and all of them
   together into one more), and the Vita's main menu gets a MODS entry to pick one. Mods that need NVSE, JIP or ENB cannot work on the Vita.
   A mod with an installer gets what it recommends; its choices are then in the mods folder as
   <mod>.choices.txt: mark others with [x] and run it again.
   Optional, before cooking: the pad's button pictures in the key hints. Download the
   "PlayStation Prompts" mod (Nexus Mods, Fallout New Vegas, mod 86805) yourself and put
   its interfaceshared0.dds here as
       newvitas-mods\playstation-prompts\interfaceshared0.dds
   (next to the "cooked" folder). Without it the hints are written as words.
   The intro film is not made by the cooker; the game starts without it.
2. With the Vita connected (VitaShell: SELECT for USB, ux0:) the cooker offers to copy
   everything at the end (only what changed). By hand: the "cooked" folder without its _work
   folder to ux0:data/newvitas/cooked, and what is in "cooked-mods" (without its
   _work folder) to ux0:data/newvitas/mods: a folder for each mod. To take a mod off the
   Vita delete its folder there; its saves stay (ux0:data/newvitas/mod-saves).
3. PS Vita prerequisites:
   - HENkaku / Enso with "Enable Unsafe Homebrew" turned on in HENkaku Settings.
   - ur0:data/libshacccg.suprx installed (e.g. via ShaRKBR33D or PIB Configuration);
     vitaGL needs it to compile shaders.
   - Recommended kernel plugins under *KERNEL in ur0:tai/config.txt:
       * DMR.skprx (unlocks up to 381 MiB main RAM for the full Mojave + game.snap)
       * CapUnlocker.skprx (unlocks the 4th CPU core for streaming and audio)
4. Install newvitas.vpk with VitaShell and play.

nvv-cooker.exe --help shows the options.

The cooker asks one thing, what the data is for:
   GameOS  sharper people, clothes and walls (about 450 MB more), used by the game by itself.
   Clean   the game alone, no additions. What an earlier cook for GameOS added is taken away.
In nvv-cooker.exe: --for gameos (without a word too) or --for clean.

Bringing a save of the original (vanilla + add-ons; not one made with mods) to the Vita:
    nvv-fosimport.exe "<Documents>\My Games\FalloutNV\Saves\Save 12 ... .fos" cooked
It writes a new numbered slot in the "saves" folder next to "cooked"; copy that slot's
folder to ux0:data/newvitas/saves/. The original save is only read.
Translations: a Russian, Polish or Czech copy (its *_lang.esp plugins and fonts) and a
simplified Chinese translation are found by themselves (the cooker says "Text: windows-1251",
"windows-1250" or "windows-936"); --code-page 1251, 1250 or 936 names it when it guesses
wrong (Hungarian and Romanian need 1250). English, German, French, Italian and Spanish need
nothing. Where the shop installed one copy a language, the English one is cooked; give
--game "<folder of another>" for that one. For Chinese, the
characters are drawn from a Chinese font of this PC (Microsoft YaHei, which Windows has;
set NVV_CJK_FONT to the file of another). A translation made as an .esp is
a mod: put it in the mods folder; the letters it needs are found from it.
New Vitas's own few words (its settings, the MODS screen) are in English or Russian.
Overclocking the Vita (e.g. PSVshell) is up to you: it raises heat and wear.

New Vitas and these tools are free software under the GNU GPL version 3 (LICENSE.txt); they
use NVForever (GPL-3.0). The source code: https://github.com/elpepi21/NVForever/tree/newvitas-source
New Vitas is not made by or affiliated with Bethesda Softworks or Microsoft.
"@ | Set-Content "$Out\README.txt" -Encoding UTF8
$size = (Get-ChildItem $Out -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("Cooker in {0} ({1:N0} MiB)" -f (Resolve-Path $Out), $size)
