# Written by Agent Studio at every daemon start; do not edit.
# Saves the JSON Claude Code sends on stdin (UTF-8, copied byte for byte) and prints nothing.
param([string]$Out)
$tmp = "$Out.$PID.tmp"
try {
    $buffer = New-Object System.IO.MemoryStream
    [Console]::OpenStandardInput().CopyTo($buffer)
    [System.IO.File]::WriteAllBytes($tmp, $buffer.ToArray())
    Move-Item -LiteralPath $tmp -Destination $Out -Force -ErrorAction Stop
} catch {
    Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
}
exit 0
