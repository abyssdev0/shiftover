# Run after cargo build --release --locked. Only the executable and its checksum are release assets.
$ErrorActionPreference = "Stop"
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item -LiteralPath (Join-Path $target "release/shiftover.exe") -Destination dist/Shiftover.exe -Force
$hash = (Get-FileHash dist/Shiftover.exe -Algorithm SHA256).Hash.ToLower()
"$hash  Shiftover.exe" | Set-Content dist/SHA256SUMS.txt -Encoding ascii

# Exercise the release binary using only the distributed file, without touching real sessions.
$previousHome = $env:SHIFTOVER_HOME
$env:SHIFTOVER_HOME = Join-Path ([IO.Path]::GetTempPath()) ("Shiftover-test-" + [guid]::NewGuid())
try {
    $status = '{"session_id":"check","context_window":{"used_percentage":31}}' | & ./dist/Shiftover.exe statusline one | Out-String
    if ($LASTEXITCODE -ne 0 -or $status.Trim() -ne "Account 1 | chat length 31%") { throw "Status line check failed" }
    $reply = '{"jsonrpc":"2.0","id":7,"method":"ping"}' | & ./dist/Shiftover.exe helpers one | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $reply.id -ne 7 -or $reply.error) { throw "Helper check failed" }
} finally {
    $env:SHIFTOVER_HOME = $previousHome
}
