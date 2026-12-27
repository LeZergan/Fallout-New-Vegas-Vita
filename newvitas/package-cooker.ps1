# Builds New Vitas's cooker and the tools it runs (Windows, release) and gathers them, with
# NVForever's schemas, in dist\newvitas-cooker\: the folder a player unzips and runs
# nvv-cooker.exe from. Nothing of the game goes in it (the tools read the player's own copy).
# Usage: powershell -File package-cooker.ps1 [-Out dist\newvitas-cooker] [-Zip]
#   -Zip: also <Out>-<version>.zip, for a release, and its SHA-256.
param([string]$Out = "dist\newvitas-cooker", [switch]$Zip)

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
# The builder's folders (and with them the Windows user's name) stay out of the programs: rustc writes
# the source files' paths into them, for its error messages (2026-12-26: hundreds in every tool).
$version = (Select-String -Path crates\nvv-cooker\Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$env:USERPROFILE\.rustup" }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$flags = @("-Ctarget-feature=+crt-static", "-Clink-arg=/PDBALTPATH:%_PDB%")
# (The last that fits is taken.)
foreach ($p in @(@($env:USERPROFILE, "home"), @($rustupHome, "rustup"), @($cargoHome, "cargo"), @((Split-Path -Parent $root), "src"), @($targetDir, "target"))) {
    foreach ($w in @($p[0].Replace("/", "\"), $p[0].Replace("\", "/")) | Select-Object -Unique) { $flags += "--remap-path-prefix=$w=$($p[1])" }
}
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
# C and C++ sources write theirs in assert(), which a release has no use for.
$env:CFLAGS_x86_64_pc_windows_msvc = "/DNDEBUG"
$env:CXXFLAGS_x86_64_pc_windows_msvc = "/DNDEBUG"
$env:CARGO_PROFILE_RELEASE_DEBUG = "0"
$env:CARGO_PROFILE_RELEASE_STRIP = "symbols"
$args = @("build", "--release", "--target", $triple)
foreach ($b in $bins) { $args += @("-p", $b[0], "--bin", $b[1]) }
& cargo @args
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
# The window over it: a workspace of its own.
& cargo build --release --target $triple --manifest-path crates\nvv-cooker-ui\Cargo.toml --target-dir $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" })
if ($LASTEXITCODE -ne 0) { throw "cargo build of the window failed" }
Remove-Item Env:\CFLAGS_x86_64_pc_windows_msvc, Env:\CXXFLAGS_x86_64_pc_windows_msvc, Env:\CARGO_ENCODED_RUSTFLAGS, Env:\CARGO_PROFILE_RELEASE_DEBUG, Env:\CARGO_PROFILE_RELEASE_STRIP

# Only a folder this script made before is replaced, and never one that holds a cook or mods.
if (Test-Path $Out) {
    if (-not (Test-Path "$Out\nvv-cooker.exe")) { throw "$Out is there and is not an earlier cooker folder" }
    foreach ($kept in "cooked", "cooked-mods", "mods", "profiles") { if (Test-Path "$Out\$kept") { throw "$Out holds '$kept': move it first" } }
    Remove-Item $Out -Recurse -Force
}
New-Item -ItemType Directory -Force $Out | Out-Null
# Built where CARGO_TARGET_DIR says (another drive when this one is full), else .\target.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
# What no program may hold: the Visual C++ runtime's name (it would need it installed), the builder's name and folders.
$never = @("VCRUNTIME140", "\Users\$env:USERNAME", "/Users/$env:USERNAME", $root, $root.Replace("\", "/"), $targetDir.Replace("/", "\"), $targetDir.Replace("\", "/"))
function Add-Program([string]$From, [string]$To) {
    $bytes = [System.IO.File]::ReadAllBytes((Resolve-Path $From))
    # As bytes, and as Windows' own wide letters, at even and odd places.
    $texts = @([System.Text.Encoding]::GetEncoding(28591).GetString($bytes), [System.Text.Encoding]::Unicode.GetString($bytes), [System.Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1))
    foreach ($n in $never) { foreach ($t in $texts) { if ($t.IndexOf($n, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "$From holds '$n'" } } }
    Copy-Item $From $To
}
foreach ($b in $bins) { Add-Program "$target\$triple\release\$($b[1]).exe" "$Out\$($b[1]).exe" }
Add-Program "$target\$triple\release\nvv-cooker-ui.exe" "$Out\New Vitas Cooker.exe"
# NVForever's schemas (GPL-3.0, its clean-room format descriptions), read by the tools.
New-Item -ItemType Directory -Force "$Out\schemas" | Out-Null
Copy-Item "..\nvforever\schemas\fnv" "$Out\schemas\fnv" -Recurse
Copy-Item "..\nvforever\schemas\nif" "$Out\schemas\nif" -Recurse
# The script functions' catalogue (schemas/script/functions.json), read next to schemas/fnv.
Copy-Item "..\nvforever\schemas\script" "$Out\schemas\script" -Recurse
# GPL-3.0 (New Vitas links NVForever, GPL-3.0): the licence's text goes with the tools.
if (Test-Path "LICENSE") { Copy-Item "LICENSE" $Out } else { Copy-Item "..\nvforever\LICENSE" "$Out\LICENSE.txt" }
@"
New Vitas cooker $version

Makes the data New Vitas needs on the PS Vita from YOUR OWN copy of Fallout: New Vegas for the
PC, from any shop. Nothing of the game comes with it. What you make is for your own use: do not share it.
Needs Windows 10 or later (64-bit) and nothing else installed.

QUICK START
1. Unpack the whole .zip into a folder of its own (not Program Files, not the game's folder).
2. Double-click "New Vitas Cooker.exe" and press Cook. It finds the game by itself; if not, choose the
   game's folder. Have about 14 GB free; about 6 GB stay (a little less for Clean).
   You can use the PC meanwhile. If it stops, run it again: it goes on from there.
3. On the Vita open VitaShell, press SELECT and connect USB; then press "Copy to the Vita".
4. Install newvitas.vpk with VitaShell and play.
Windows may warn of an unknown program, because it is not signed: "More info", then "Run anyway".

YOUR COPY OF THE GAME
Any for the PC will do: any language, with or without add-ons, on any drive and in any folder.
- Choose its folder, one above it, or drop a file of it or a shortcut to it on the window.
- Still in the files it was downloaded in (several .zip, a .7z or .rar)? The window offers to unpack it. The
  programs in them are left there: to play that copy on the PC too, unpack it yourself.
- An add-on, sounds or voices missing or damaged? The window names them, and the rest is cooked. Only
  FalloutNV.esm, "Fallout - Meshes.bsa" and "Fallout - Textures.bsa" cannot be done without.
- An installer or a disc image has to be installed first. The console versions do not work.

GAMEOS OR CLEAN
   GameOS  sharper people, clothes and walls (about 450 MB more), used by the game by itself.
   Clean   the game alone, for a Vita without GameOS.
You can change it later; the game is not cooked again for it.

MODS
Drop them on the window, or put them in the "mods" folder as you downloaded them (.zip, .7z, .rar,
.esp, .esm, .bsa, folders), and press Cook. Each gets a folder of its own, and with several there is one
more with all of them; pick one on the Vita under MODS in the main menu. The game's data stays as it is.
Mods that need NVSE, JIP or ENB cannot work on the Vita. A mod with an installer gets what it recommends;
its choices are then in the mods folder as <mod>.choices.txt: mark others with [x] and cook again.

WHAT THE VITA NEEDS
- HENkaku or Enso, with "Enable Unsafe Homebrew" on in HENkaku Settings.
- ur0:data/libshacccg.suprx (made by ShaRKBR33D, for one).
- Recommended, under *KERNEL in ur0:tai/config.txt: DMR.skprx (more memory) and CapUnlocker.skprx (the
  fourth processor core).

IF SOMETHING GOES WRONG
- "Show the log" in the window, or cooked\cook-log.txt. It names folders of your PC: look it over before you
  post it.
- Parts missing: unpack the .zip again; an antivirus program may have taken a file away.
- The game is damaged: let Steam, GOG or Epic check its files, or download it again.
- Something was left out because it did not cook: the game plays without it. Press "Update the game's
  data" to try again after what was missing is there.

COPYING BY HAND (FTP)
   cooked  (without its _work folder)              ->  ux0:data/newvitas/cooked
   each folder in cooked-mods  (without _work)     ->  ux0:data/newvitas/mods/<its name>
To take a mod off the Vita delete its folder there; its saves stay in ux0:data/newvitas/mod-saves.

MORE
- nvv-cooker.exe is the same without the window; nvv-cooker.exe --help shows its options.
- Languages: English, German, French, Italian and Spanish need nothing. Russian, Polish, Czech and simplified
  Chinese are found by themselves; if not, nvv-cooker.exe --code-page 1251, 1250 or 936. A translation made
  as an .esp is a mod. Where the shop installed one copy a language, English is cooked: choose the folder of
  another for that one. New Vitas's own few words are in English or Russian.
- A save of the PC game (made without mods):
     nvv-fosimport.exe "<Documents>\My Games\FalloutNV\Saves\<save>.fos" cooked
  makes a new folder in "saves" next to "cooked": copy it to ux0:data/newvitas/saves/. The save is only read.
- The pad's button pictures in the key hints: "PlayStation Prompts" (Nexus Mods, Fallout New Vegas, mod
  86805). Before cooking put its interfaceshared0.dds here as
     newvitas-mods\playstation-prompts\interfaceshared0.dds
  Without it the hints are words.

New Vitas and these tools are free software under the GNU GPL version 3 (LICENSE.txt); they use NVForever
(GPL-3.0). The source code: https://github.com/elpepi21/NVForever/tree/newvitas-source
New Vitas is not made by or affiliated with Bethesda Softworks or Microsoft.
"@ | Set-Content "$Out\README.txt" -Encoding UTF8
$size = (Get-ChildItem $Out -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("Cooker in {0} ({1:N0} MiB)" -f (Resolve-Path $Out), $size)
if ($Zip) {
    $file = "$Out-$version.zip"
    if (Test-Path $file) { throw "$file is there already" }
    Compress-Archive -Path $Out -DestinationPath $file
    Write-Host ("{0} ({1:N0} MiB)  SHA-256 {2}" -f $file, ((Get-Item $file).Length / 1MB), (Get-FileHash $file -Algorithm SHA256).Hash)
}
