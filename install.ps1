<#
larp-rpc installer for Windows: Discord Rich Presence for GTA VI under larp.

Install or update (PowerShell, no administrator rights needed):
  irm https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.ps1 | iex

Remove it again:
  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.ps1))) -Uninstall

It puts larp-rpc.exe in %LOCALAPPDATA%\Programs\larp-rpc, adds a Start menu entry, lets it start
with Windows and starts it. larp-rpc then keeps itself up to date.
#>

function Install-LarpRpc {
    param([switch]$Uninstall, [string]$Version = '', [switch]$NoStart)

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # the progress bar slows Invoke-WebRequest down a lot
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $repo = 'wildesPepega/larp-rpc'
    $asset = 'larp-rpc-x86_64-windows.exe'
    $dir = Join-Path $env:LOCALAPPDATA 'Programs\larp-rpc'
    $exe = Join-Path $dir 'larp-rpc.exe'
    $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'larp-rpc.lnk'
    $runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    $headers = @{ 'User-Agent' = 'larp-rpc-installer'; 'Accept' = 'application/vnd.github+json' }
    $api = if ($env:LARP_RPC_API) { $env:LARP_RPC_API } else { "https://api.github.com/repos/$repo/releases?per_page=30" }
    $download = if ($env:LARP_RPC_DOWNLOAD) { $env:LARP_RPC_DOWNLOAD } else { "https://github.com/$repo/releases/download" }

    function Stop-Running {
        Get-Process -Name 'larp-rpc' -ErrorAction SilentlyContinue | Stop-Process -Force
        Start-Sleep -Milliseconds 700
    }

    if ($Uninstall) {
        Stop-Running
        Remove-ItemProperty -Path $runKey -Name 'larp-rpc' -ErrorAction SilentlyContinue
        Remove-Item -Force $lnk -ErrorAction SilentlyContinue
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
        Write-Host "larp-rpc removed. Settings and log stay in $env:APPDATA\larp-rpc and $env:LOCALAPPDATA\larp-rpc."
        return
    }

    if (-not [Environment]::Is64BitOperatingSystem) { throw 'larp-rpc needs 64-bit Windows' }

    if (-not $Version) {
        $list = Invoke-RestMethod -Uri $api -Headers $headers
        # newest stable release, else the newest prerelease (the list comes newest first)
        $stable = $null; $pre = $null
        foreach ($r in $list) {
            if ($r.draft) { continue }
            if (-not $r.prerelease) { if (-not $stable) { $stable = $r.tag_name } }
            elseif (-not $pre) { $pre = $r.tag_name }
        }
        $Version = if ($stable) { $stable } else { $pre }
        if (-not $Version) { throw "found no release at $api" }
    }

    Write-Host "larp-rpc: downloading $Version"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "larp-rpc-install-$PID"
    New-Item -ItemType Directory -Force $tmp | Out-Null
    try {
        $file = Join-Path $tmp $asset
        $sums = Join-Path $tmp 'SHA256SUMS'
        Invoke-WebRequest -UseBasicParsing -Headers $headers -Uri "$download/$Version/$asset" -OutFile $file
        Invoke-WebRequest -UseBasicParsing -Headers $headers -Uri "$download/$Version/SHA256SUMS" -OutFile $sums

        $want = $null
        foreach ($line in Get-Content $sums) {
            if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+)$' -and $Matches[2].Trim() -eq $asset) {
                $want = $Matches[1].ToLowerInvariant()
            }
        }
        if (-not $want) { throw "SHA256SUMS of $Version has no line for $asset" }
        $got = (Get-FileHash -Algorithm SHA256 $file).Hash.ToLowerInvariant()
        if ($got -ne $want) { throw "checksum mismatch for ${asset}: got $got, expected $want" }

        Stop-Running
        New-Item -ItemType Directory -Force $dir | Out-Null
        Get-ChildItem $dir -Filter 'larp-rpc.exe.old*' | Remove-Item -Force -ErrorAction SilentlyContinue
        Move-Item -Force $file $exe
    }
    finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($lnk)
    $shortcut.TargetPath = $exe
    $shortcut.WorkingDirectory = $dir
    $shortcut.Description = 'Discord Rich Presence for GTA VI under larp'
    $shortcut.Save()

    Start-Process -FilePath $exe -ArgumentList 'autostart', 'on' -Wait -WindowStyle Hidden
    if (-not $NoStart) { Start-Process -FilePath $exe }
    Write-Host "larp-rpc $Version installed to $exe. It sits in the tray, starts with Windows and updates itself."
}

Install-LarpRpc @args
