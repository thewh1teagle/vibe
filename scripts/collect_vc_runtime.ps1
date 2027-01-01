# Copies the VC++ runtime DLLs that vibe-server.exe imports into -Out, from the redistributable
# folder of the Visual Studio that built it. The DLLs import each other, so the walk follows them.
param(
    [Parameter(Mandatory)] [string] $Binary,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = "Stop"

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -property installationPath
if (-not $vs) { throw "Visual Studio not found" }
$dumpbin = Get-ChildItem "$vs\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" |
    Sort-Object { [version] $_.FullName.Split('\MSVC\')[1].Split('\')[0] } | Select-Object -Last 1
# The newest redistributable: the DLLs work with every older compiler, never with a newer one.
$redist = Get-ChildItem "$vs\VC\Redist\MSVC" -Directory | Where-Object { $_.Name -match '^\d+\.\d+\.\d+$' } |
    Sort-Object { [version] $_.Name } | Select-Object -Last 1
if (-not $dumpbin -or -not $redist) { throw "dumpbin or the VC++ redistributable folder not found under $vs" }
$available = @{}
Get-ChildItem "$($redist.FullName)\x64\Microsoft.VC*" -Recurse -Filter *.dll | ForEach-Object { $available[$_.Name.ToLower()] = $_.FullName }

function Get-Imports([string] $File) {
    & $dumpbin.FullName /nologo /dependents $File | ForEach-Object { $_.Trim().ToLower() } | Where-Object { $_ -match '^[\w.-]+\.dll$' }
}

New-Item -ItemType Directory -Force $Out | Out-Null
$seen = @{}
$queue = [System.Collections.Generic.Queue[string]]::new()
$queue.Enqueue((Resolve-Path $Binary).Path)
while ($queue.Count -gt 0) {
    foreach ($name in Get-Imports $queue.Dequeue()) {
        if ($seen[$name]) { continue }
        $seen[$name] = $true
        if ($available[$name]) {
            Copy-Item $available[$name] $Out
            $queue.Enqueue($available[$name])
            Write-Host "$name $((Get-Item $available[$name]).VersionInfo.FileVersion)"
        } elseif ($name -match '^(msvcp|vcruntime|vcomp|concrt)') {
            throw "$name is imported but not in $($redist.FullName)"
        }
    }
}
if (-not (Get-ChildItem $Out -Filter *.dll)) { throw "the binary imports no VC++ runtime; drop this step" }
