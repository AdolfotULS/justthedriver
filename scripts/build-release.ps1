# Builds both programs for other people: without the folders of this computer, and with their SHA-256.
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$output = Join-Path $root 'target\dist'
$programs = 'JustTheDriver.exe', 'justthedriver-cli.exe'

# These lists are added to the ones of .cargo\config.toml, unlike the RUSTFLAGS variable.
$flags = foreach ($place in @{ 'cargo' = $cargo; 'rustup' = $rustup; 'justthedriver' = $root }.GetEnumerator()) {
    "'--remap-path-prefix=$($place.Value)=$($place.Key)'"
}
$config = "target.x86_64-pc-windows-msvc.rustflags=[$($flags -join ',')]"
Push-Location $root
try {
    cargo build --release --locked --target x86_64-pc-windows-msvc --config $config
    if ($LASTEXITCODE -ne 0) { throw 'the build failed' }
}
finally { Pop-Location }

New-Item -ItemType Directory -Force $output | Out-Null
$folders = $root, $cargo, $rustup, $env:USERPROFILE | Select-Object -Unique
$sums = foreach ($name in $programs) {
    $file = Join-Path $output $name
    Copy-Item (Join-Path $root "target\x86_64-pc-windows-msvc\release\$name") $file
    $bytes = [IO.File]::ReadAllBytes($file)
    # The second reading of UTF-16 finds the texts that start at an odd position.
    $texts = [Text.Encoding]::GetEncoding(28591).GetString($bytes),
        [Text.Encoding]::Unicode.GetString($bytes),
        [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
    foreach ($folder in $folders) {
        foreach ($path in $folder, $folder.Replace('\', '/')) {
            foreach ($text in $texts) {
                if ($text.IndexOf($path, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                    throw "$name contains a folder of this computer"
                }
            }
        }
    }
    "$((Get-FileHash $file -Algorithm SHA256).Hash.ToLower())  $name"
}
[IO.File]::WriteAllText((Join-Path $output 'SHA256SUMS.txt'), ($sums -join "`n") + "`n")
$sums
