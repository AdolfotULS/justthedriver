# Writes the winget and Scoop manifests of a published version from the SHA-256 of its programs.
param(
    [Parameter(Mandatory)] [string] $Sums,
    [Parameter(Mandatory)] [string] $Output,
    [string] $Date = (Get-Date -Format 'yyyy-MM-dd')
)
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$version = (cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $root 'Cargo.toml') | ConvertFrom-Json).packages[0].version
$repository = 'https://github.com/AdolfotULS/justthedriver'
$download = "$repository/releases/download/v$version"
$id = 'AdolfotULS.JustTheDriver'
$summary = 'Installs the official NVIDIA driver with only the components that you choose'
$hashes = @{}
foreach ($line in Get-Content $Sums) {
    $hash, $name = $line -split '  ', 2
    $hashes[$name] = $hash
}
foreach ($name in 'JustTheDriver.exe', 'justthedriver-cli.exe') {
    if ($hashes[$name] -notmatch '^[0-9a-f]{64}$') { throw "$Sums does not have the SHA-256 of $name" }
}

function Write-Manifest($Path, $Text) {
    New-Item -ItemType Directory -Force (Split-Path $Path) | Out-Null
    [IO.File]::WriteAllText($Path, ($Text -replace "`r`n", "`n") + "`n")
}

$Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
$winget = Join-Path $Output "winget\manifests\a\AdolfotULS\JustTheDriver\$version"
$schema = '1.10.0'
Write-Manifest "$winget\$id.yaml" @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.version.$schema.schema.json
PackageIdentifier: $id
PackageVersion: $version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: $schema
"@
Write-Manifest "$winget\$id.locale.en-US.yaml" @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.defaultLocale.$schema.schema.json
PackageIdentifier: $id
PackageVersion: $version
PackageLocale: en-US
Publisher: AdolfotULS
PublisherUrl: https://github.com/AdolfotULS
PublisherSupportUrl: $repository/issues
PackageName: JustTheDriver
PackageUrl: $repository
License: MIT OR Apache-2.0
LicenseUrl: $repository#license
ShortDescription: $summary
Tags:
- driver
- gpu
- graphics
- nvidia
ReleaseNotesUrl: $repository/releases/tag/v$version
ManifestType: defaultLocale
ManifestVersion: $schema
"@
Write-Manifest "$winget\$id.installer.yaml" @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.installer.$schema.schema.json
PackageIdentifier: $id
PackageVersion: $version
Platform:
- Windows.Desktop
MinimumOSVersion: 10.0.0.0
InstallerType: exe
Scope: machine
InstallModes:
- silent
- silentWithProgress
InstallerSwitches:
  Silent: /install
  SilentWithProgress: /install
UpgradeBehavior: install
ElevationRequirement: elevatesSelf
ProductCode: JustTheDriver
ReleaseDate: $Date
Installers:
- Architecture: x64
  InstallerUrl: $download/JustTheDriver.exe
  InstallerSha256: $($hashes['JustTheDriver.exe'].ToUpper())
ManifestType: installer
ManifestVersion: $schema
"@

$scoop = [ordered]@{
    version = $version
    description = $summary
    homepage = $repository
    license = 'MIT|Apache-2.0'
    architecture = [ordered]@{
        '64bit' = [ordered]@{
            url = @("$download/JustTheDriver.exe", "$download/justthedriver-cli.exe")
            hash = @($hashes['JustTheDriver.exe'], $hashes['justthedriver-cli.exe'])
        }
    }
    bin = 'justthedriver-cli.exe'
    shortcuts = , @('JustTheDriver.exe', 'JustTheDriver')
    persist = 'JustTheDriver-drivers'
    checkver = 'github'
    autoupdate = [ordered]@{
        architecture = [ordered]@{
            '64bit' = [ordered]@{
                url = @("$repository/releases/download/v`$version/JustTheDriver.exe", "$repository/releases/download/v`$version/justthedriver-cli.exe")
            }
        }
        hash = [ordered]@{ url = '$baseurl/SHA256SUMS.txt' }
    }
}
Write-Manifest (Join-Path $Output 'scoop\justthedriver.json') ($scoop | ConvertTo-Json -Depth 8)
