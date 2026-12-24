# Run in Windows PowerShell under the account that installed the app.
[CmdletBinding()]
param(
    [string]$Name = '*Minecraft*',
    [string]$GameDirectory,
    [string]$Destination = (Join-Path $PWD 'UPP-export'),
    [switch]$IncludeBinaries,
    # Copy the whole package folder with subfolders (game data such as Minecraft's data\).
    [switch]$IncludeContent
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

function Copy-PackageContent {
    param([string]$Source, [string]$OutputPath)
    $root = (Get-Item -LiteralPath $Source).FullName.TrimEnd('\')
    $copied = 0; $bytes = 0; $failed = 0
    $files = @(Get-ChildItem -LiteralPath $root -File -Recurse -Force -ErrorAction SilentlyContinue -ErrorVariable listErrors |
        Where-Object { -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) })
    foreach ($err in $listErrors) { Write-Warning "Cannot list $($err.TargetObject)"; $failed++ }
    foreach ($item in $files) {
        $relative = $item.FullName.Substring($root.Length + 1)
        $target = Join-Path $OutputPath $relative
        if ((Test-Path -LiteralPath $target) -and (Get-Item -LiteralPath $target).Length -eq $item.Length) { continue }
        $parent = Split-Path -Parent $target
        if (-not (Test-Path -LiteralPath $parent)) { New-Item -ItemType Directory -Path $parent | Out-Null }
        try {
            Copy-Item -LiteralPath $item.FullName -Destination $target -ErrorAction Stop
            $copied++; $bytes += $item.Length
        } catch {
            Write-Warning "Skipped ${relative}: $($_.Exception.Message)"
            $failed++
        }
        if ($copied % 200 -eq 0) {
            Write-Progress -Activity "Copying $root" -Status $relative -PercentComplete ([int](100 * $copied / [Math]::Max(1, $files.Count)))
        }
    }
    Write-Progress -Activity "Copying $root" -Completed
    Write-Output ("Copied {0} files, {1:N0} MiB; {2} failed" -f $copied, ($bytes / 1MB), $failed)
}

function Export-Folder {
    param([string]$Source, [string]$OutputPath)
    if ($IncludeContent) { Copy-PackageContent -Source $Source -OutputPath $OutputPath }
    else { Copy-PackageFiles -Source $Source -OutputPath $OutputPath }
}

if ($GameDirectory) {
    $source = (Get-Item -LiteralPath $GameDirectory).FullName
    $configs = Get-ChildItem -LiteralPath $source -File | Where-Object { $_.Name -in @('MicrosoftGame.config','AppxManifest.xml') }
    if (-not $configs) {
        throw 'Choose the game folder containing MicrosoftGame.config or AppxManifest.xml (often Content).'
    }
    $outputDir = New-Item -ItemType Directory -Path $Destination
    Export-Folder -Source $source -OutputPath $outputDir.FullName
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
            Export-Folder -Source $pkg.InstallLocation -OutputPath $outputDir.FullName
        }
    }
}
Write-Output "Export directory: $Destination"
