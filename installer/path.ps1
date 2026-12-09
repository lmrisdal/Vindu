# Adds or removes a folder in the current user's PATH. Used by the installer.
#
# Works on the raw registry value so entries like %USERPROFILE%\bin stay
# unexpanded, and never truncates a long PATH.
param(
    [Parameter(Mandatory)][string]$Dir,
    [switch]$Remove
)
$ErrorActionPreference = 'Stop'

$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
try {
    $current = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    $target = $Dir.TrimEnd('\')

    # Drop empty entries and any existing copy of $Dir (case-insensitive).
    $parts = @($current -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $target })
    if (-not $Remove) { $parts += $target }

    if ($parts.Count -eq 0) {
        $key.DeleteValue('Path', $false)
    } else {
        $key.SetValue('Path', ($parts -join ';'), [Microsoft.Win32.RegistryValueKind]::ExpandString)
    }
} finally {
    $key.Close()
}
