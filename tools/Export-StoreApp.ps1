# Run in Windows PowerShell under the account that installed the app.
[CmdletBinding()]
param(
    [string]$Name = '*Minecraft*',
    [string]$GameDirectory,
    [string]$Destination = (Join-Path $PWD 'UPP-export'),
    [switch]$IncludeBinaries
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Destination) {
    throw "Choose a new -Destination to avoid mixing builds: $Destination"
}

function Copy-PackageFiles {
    param([string]$Source, [string]$OutputPath)
    try {
        $items = @(Get-ChildItem -LiteralPath $Source -File -ErrorAction Stop)
    } catch {
        Write-Warning "Cannot list $Source. Keeping available manifest data. $($_.Exception.Message)"
        return
    }
    foreach ($item in $items) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
        $config = $item.Name -in @('MicrosoftGame.config','AppxManifest.xml')
        $binary = $IncludeBinaries -and $item.Extension -in @('.exe','.dll','.winmd')
        if (-not ($config -or $binary)) { continue }
        $target = Join-Path $OutputPath $item.Name
        if (Test-Path -LiteralPath $target) { continue }
        try {
            Copy-Item -LiteralPath $item.FullName -Destination $target -ErrorAction Stop
            Write-Output "Copied $($item.Name)"
        } catch {
            Write-Warning "Skipped $($item.Name): $($_.Exception.Message)"
        }
    }
}

if ($GameDirectory) {
    $source = (Get-Item -LiteralPath $GameDirectory).FullName
    $configs = Get-ChildItem -LiteralPath $source -File | Where-Object { $_.Name -in @('MicrosoftGame.config','AppxManifest.xml') }
    if (-not $configs) {
        throw 'Choose the game folder containing MicrosoftGame.config or AppxManifest.xml (often Content).'
    }
    $outputDir = New-Item -ItemType Directory -Path $Destination
    Copy-PackageFiles -Source $source -OutputPath $outputDir.FullName
} else {
    $packages = @(Get-AppxPackage -Name $Name -PackageTypeFilter Main)
    if (-not $packages.Count) { throw 'No matching packages. Try -GameDirectory with the installed game folder.' }
    $packages | Select-Object Name,Version,Architecture,InstallLocation | Format-List
    foreach ($pkg in $packages) {
        $outputDir = New-Item -ItemType Directory -Path (Join-Path $Destination $pkg.PackageFullName)
        $pkg | Select-Object Name,Version,Architecture,PackageFullName,PackageFamilyName |
            ConvertTo-Json | Set-Content -LiteralPath (Join-Path $outputDir.FullName 'package.json') -Encoding UTF8
        try {
            $manifest = Get-AppxPackageManifest -Package $pkg.PackageFullName
            $manifest.Save((Join-Path $outputDir.FullName 'AppxManifest.xml'))
        } catch {
            Write-Warning "Cannot export manifest via Appx: $($_.Exception.Message)"
        }
        if ($pkg.InstallLocation) {
            Copy-PackageFiles -Source $pkg.InstallLocation -OutputPath $outputDir.FullName
        }
    }
}
Write-Output "Export directory: $Destination"
