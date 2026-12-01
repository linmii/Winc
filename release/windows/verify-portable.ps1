param(
    [Parameter(Mandatory)][string]$Archive,
    [switch]$SkipMacosServers
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $Archive).Path)
try {
    $files = @{}
    foreach ($entry in $zip.Entries) {
        $name = $entry.FullName.Replace('\', '/')
        if ($name.EndsWith('/')) { continue }
        if ($files.ContainsKey($name)) { throw "duplicate archive entry: $name" }
        $files[$name] = $entry
    }
    $required = @('winc.exe', 'winc-pty.exe', 'conpty.dll', 'OpenConsole.exe', 'winc-watch',
        'winc-server-Linux-x86_64', 'winc-server-Linux-aarch64',
        'winc-server-Darwin-arm64', 'winc-server-Darwin-x86_64',
        'winc-server-Windows-x86_64', 'winc-server-Windows-aarch64', 'bin/winc', 'bin/winc.cmd',
        'data/README.txt', 'LICENSE', 'NOTICE', 'winc.ico')
    if ($SkipMacosServers) { $required = @($required | Where-Object { $_ -notlike 'winc-server-Darwin-*' }) }
    # Exact membership excludes bundled plugins, installer markers, user state and compiler output.
    foreach ($name in $required) {
        if (-not $files.ContainsKey($name) -or $files[$name].Length -eq 0) { throw "missing or empty: $name" }
    }
    foreach ($name in $files.Keys) {
        if ($name -notin $required) { throw "unexpected archive file: $name" }
    }
    function Read-EntryBytes([string]$Name) {
        $inputStream = $files[$Name].Open()
        $buffer = [IO.MemoryStream]::new()
        try {
            $inputStream.CopyTo($buffer)
            return ,$buffer.ToArray()
        } finally {
            $inputStream.Dispose()
            $buffer.Dispose()
        }
    }
    $windows = @(@('winc.exe', 0x8664), @('winc-pty.exe', 0x8664),
        @('conpty.dll', 0x8664), @('OpenConsole.exe', 0x8664),
        @('winc-server-Windows-x86_64', 0x8664), @('winc-server-Windows-aarch64', 0xaa64))
    foreach ($pair in $windows) {
        $name = $pair[0]
        $bytes = Read-EntryBytes $name
        if ($bytes.Length -lt 64 -or $bytes[0] -ne 0x4d -or $bytes[1] -ne 0x5a) { throw "invalid PE: $name" }
        $pe = [BitConverter]::ToInt32($bytes, 60)
        if ($pe -lt 0 -or $pe -gt $bytes.Length - 6 -or
            [BitConverter]::ToUInt32($bytes, $pe) -ne 0x00004550 -or
            [BitConverter]::ToUInt16($bytes, $pe + 4) -ne $pair[1]) { throw "wrong Windows architecture: $name" }
    }
    foreach ($pair in @(@('winc-watch', 62), @('winc-server-Linux-x86_64', 62), @('winc-server-Linux-aarch64', 183))) {
        $bytes = Read-EntryBytes $pair[0]
        if ($bytes.Length -lt 20 -or [BitConverter]::ToUInt32($bytes, 0) -ne 0x464c457f -or
            $bytes[4] -ne 2 -or $bytes[5] -ne 1 -or
            [BitConverter]::ToUInt16($bytes, 18) -ne $pair[1]) { throw "wrong Linux binary: $($pair[0])" }
    }
    if (-not $SkipMacosServers) {
        foreach ($pair in @(@('winc-server-Darwin-arm64', 0x0100000c), @('winc-server-Darwin-x86_64', 0x01000007))) {
            $bytes = Read-EntryBytes $pair[0]
            if ($bytes.Length -lt 32 -or [BitConverter]::ToUInt32($bytes, 0) -ne 0xfeedfacfUL -or
                [BitConverter]::ToUInt32($bytes, 4) -ne $pair[1]) { throw "wrong macOS binary: $($pair[0])" }
        }
    }
    if (([Text.Encoding]::UTF8.GetString((Read-EntryBytes 'bin/winc'))).Contains("`r")) {
        throw 'WSL launcher must use LF line endings'
    }
    $serverCount = @($required | Where-Object { $_ -like 'winc-server-*' }).Count
    Write-Host "Verified $($files.Count) portable files, Windows x64 and $serverCount remote servers."
} finally {
    $zip.Dispose()
}
