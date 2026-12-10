#requires -Version 7.2
[CmdletBinding()]
param(
  [switch]$PreviewSettings,
  [switch]$Once,
  [switch]$Check,
  [switch]$Offline,
  [switch]$SmokeTest
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$cargo = (Get-Command cargo -CommandType Application).Source
$cargoOptions = @('--locked')
if ($Offline) { $cargoOptions += '--offline' }

function Stop-OwnedProcess([Diagnostics.Process]$Process) {
  if ($null -eq $Process) { return }
  try {
    if (!$Process.HasExited) {
      try { $Process.Kill() } catch [InvalidOperationException] {
        if (!$Process.HasExited) { throw }
      }
      [void]$Process.WaitForExit(5000)
    }
  } finally {
    $Process.Dispose()
  }
}

function Build-DevApp {
  $executable = $null
  & $cargo build @cargoOptions --bin Mistypo --message-format=json-render-diagnostics |
    ForEach-Object {
      $message = ConvertFrom-Json -InputObject $_
      if ($message.reason -eq 'compiler-message' -and $message.message.rendered) {
        [Console]::Error.Write($message.message.rendered)
      } elseif ($message.reason -eq 'compiler-artifact' -and
        $message.target.name -eq 'Mistypo' -and $message.executable) {
        $executable = $message.executable
      }
    }
  if ($LASTEXITCODE -eq 0 -and $executable -and (Test-Path -LiteralPath $executable -PathType Leaf)) {
    return $executable
  }
}

function Start-DevApp([string]$Executable) {
  # Run a copy, so Cargo can relink even while the last good build is running.
  $stage = Join-Path (Split-Path -Parent $Executable) "mistypo-dev-$PID"
  New-Item -ItemType Directory -Force -Path $stage | Out-Null
  $stagedExe = Join-Path $stage 'Mistypo.exe'
  Copy-Item -LiteralPath $Executable -Destination $stagedExe -Force
  $start = [Diagnostics.ProcessStartInfo]::new($stagedExe)
  $start.WorkingDirectory = $PSScriptRoot
  $start.UseShellExecute = $false
  $start.CreateNoWindow = $true
  $start.ArgumentList.Add('--dev')
  if ($SmokeTest) { $start.ArgumentList.Add('--smoke-test') }
  elseif ($PreviewSettings) { $start.ArgumentList.Add('--preview-settings') }
  return [Diagnostics.Process]::Start($start)
}

$watcher = $null
$devApp = $null
Push-Location -LiteralPath $PSScriptRoot
try {
  if ($Check) {
    & $cargo check @cargoOptions --all-targets
    exit $LASTEXITCODE
  }
  if ($Once -or $SmokeTest) {
    $exe = Build-DevApp
    if (!$exe) { exit 1 }
    $devApp = Start-DevApp $exe
    while (!$devApp.WaitForExit(250)) {}
    exit $devApp.ExitCode
  }

  $watchTool = Get-Command watchexec -CommandType Application -ErrorAction SilentlyContinue
  if (!$watchTool) {
    throw 'Watchexec is required for watch mode. Use -Once without it.'
  }
  $watch = [Diagnostics.ProcessStartInfo]::new($watchTool.Source)
  $watch.WorkingDirectory = $PSScriptRoot
  $watch.UseShellExecute = $false
  $watch.CreateNoWindow = $true
  $watch.RedirectStandardOutput = $true
  foreach ($arg in @('--only-emit-events', '--quiet', '--debounce', '300ms', '--no-vcs-ignore', '--no-project-ignore',
      '--watch', 'src', '--watch', 'Cargo.toml', '--watch', 'build.rs', '--exts', 'rs,toml,ftl,ini,lang,txt,json,svg,ico')) {
    $watch.ArgumentList.Add($arg)
  }
  foreach ($directory in @('locales', 'assets')) {
    if (Test-Path -LiteralPath (Join-Path $PSScriptRoot $directory) -PathType Container) {
      $watch.ArgumentList.Add('--watch')
      $watch.ArgumentList.Add($directory)
    }
  }
  $watcher = [Diagnostics.Process]::Start($watch)
  $change = $watcher.StandardOutput.ReadLineAsync()
  Write-Host 'Watching Mistypo. Save to rebuild; Ctrl+C stops this watcher and its app.'
  $build = $true
  while ($true) {
    if ($build) {
      $exe = Build-DevApp
      if ($exe) {
        Stop-OwnedProcess $devApp
        $devApp = Start-DevApp $exe
        Write-Host "Started Mistypo (PID $($devApp.Id))."
      } else {
        Write-Warning 'Build failed. The last working instance, if any, is still running.'
      }
      $build = $false
    }
    if ($null -ne $devApp -and $devApp.HasExited) {
      $code = $devApp.ExitCode
      $devApp.Dispose()
      $devApp = $null
      if ($code -eq 0) { break }
      Write-Warning "Mistypo exited with code $code. Save a file to try again."
    }
    if (!$change.Wait(250)) { continue }
    if ($null -eq $change.GetAwaiter().GetResult()) {
      throw 'Watchexec stopped unexpectedly.'
    }
    do { $change = $watcher.StandardOutput.ReadLineAsync() }
    while ($change.IsCompletedSuccessfully -and $null -ne $change.Result)
    $build = $true
  }
} finally {
  Stop-OwnedProcess $devApp
  Stop-OwnedProcess $watcher
  Pop-Location
}
