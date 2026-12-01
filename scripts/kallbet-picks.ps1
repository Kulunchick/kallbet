<#
.SYNOPSIS
    Where to pick: the forecaster's own view of the upcoming Matches.

.DESCRIPTION
    Runs `kallbet-ai forecast --json` and prints a compact coloured table:
    start (local time), Match, pick with its probability, a "coin flip" flag
    (max(p, 1-p) < 55%: take the underdog there only while behind the League
    leader), the suggested exact score and the MVP suggestion (top-3).

    Default (-Server): over ssh on the KallBet server, inside the sidecar
    container (`docker compose --profile sidecar exec -T sidecar kallbet-ai
    forecast --json ...` in -RemoteDir). The ssh host, key and known-hosts file
    come from the parameters or KALLBET_SSH_HOST / KALLBET_SSH_KEY /
    KALLBET_SSH_KNOWN_HOSTS; nothing is hard-coded and none of them is printed.

    -Local: runs a local kallbet-ai binary against a local sidecar database
    (-DbPath) and models directory (-Models).

    The tool reads only the forecaster's feature store and model files, never
    a Prediction of a League member or a bot. Works on the server only after
    the spec #67 deploy and the feature-store backfill (docs/sidecar.md).

    Windows PowerShell 5.1 compatible.

.EXAMPLE
    .\scripts\kallbet-picks.ps1 -Days 1
.EXAMPLE
    .\scripts\kallbet-picks.ps1 -Event 8040 -Variant lgbm-ext
.EXAMPLE
    .\scripts\kallbet-picks.ps1 -Local -DbPath .\sidecar.db -Models .\forecaster\models
#>
[CmdletBinding(DefaultParameterSetName = 'Server')]
param(
    [Parameter(ParameterSetName = 'Server')]
    [switch]$Server,
    [Parameter(ParameterSetName = 'Local', Mandatory = $true)]
    [switch]$Local,

    # HLTV event id (the KallBet Event id); excludes -Days.
    [ValidateRange(1, 99999999)]
    [long]$Event,
    # Matches starting within the next N days (the tool's default: 2).
    [ValidateRange(1, 60)]
    [int]$Days,
    [ValidateSet('ensemble', 'lgbm-ext', 'logreg-ext')]
    [string]$Variant,
    [ValidateSet('s', 'a', 'b', 'c')]
    [string]$Tier,
    # Run the PandaScore upcoming pass first (HLTV only when enabled there).
    [switch]$Collect,
    # Print the tool's JSON instead of the table.
    [switch]$Json,

    [Parameter(ParameterSetName = 'Server')]
    [string]$SshHost = $env:KALLBET_SSH_HOST,
    [Parameter(ParameterSetName = 'Server')]
    [string]$SshKey = $env:KALLBET_SSH_KEY,
    [Parameter(ParameterSetName = 'Server')]
    [string]$KnownHosts = $env:KALLBET_SSH_KNOWN_HOSTS,
    [Parameter(ParameterSetName = 'Server')]
    [ValidatePattern('^[A-Za-z0-9_./-]+$')]
    [string]$RemoteDir = '/opt/kallbet',

    [Parameter(ParameterSetName = 'Local')]
    [string]$Binary,
    [Parameter(ParameterSetName = 'Local')]
    [string]$DbPath = $env:KALLBET_SIDECAR_DB,
    [Parameter(ParameterSetName = 'Local')]
    [string]$Models = $env:KALLBET_MODELS_DIR
)

$ErrorActionPreference = 'Stop'

function Stop-WithError([string]$Message) {
    Write-Host "kallbet-picks: $Message" -ForegroundColor Red
    exit 1
}

if ($PSBoundParameters.ContainsKey('Event') -and $PSBoundParameters.ContainsKey('Days')) {
    Stop-WithError '-Event and -Days exclude each other.'
}

# The tool's arguments (validated above, so safe on a remote shell line).
$toolArgs = @('forecast', '--json')
if ($PSBoundParameters.ContainsKey('Event')) { $toolArgs += @('--event', [string]$Event) }
if ($PSBoundParameters.ContainsKey('Days')) { $toolArgs += @('--days', [string]$Days) }
if ($Variant) { $toolArgs += @('--variant', $Variant) }
if ($Tier) { $toolArgs += @('--tier', $Tier) }
if ($Collect) { $toolArgs += '--collect' }

$previousEncoding = [Console]::OutputEncoding
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
try {
    if ($PSCmdlet.ParameterSetName -eq 'Local') {
        if (-not $Binary) {
            $Binary = Join-Path $PSScriptRoot '..\target\release\kallbet-ai.exe'
        }
        if (-not (Test-Path -LiteralPath $Binary)) {
            Stop-WithError "no kallbet-ai binary at $Binary (cargo build --release -p kallbet-ai, or -Binary)."
        }
        if (-not $DbPath) { Stop-WithError 'pass -DbPath (or set KALLBET_SIDECAR_DB): the local sidecar database.' }
        if (-not (Test-Path -LiteralPath $DbPath)) { Stop-WithError "no database at $DbPath." }
        if (-not $Models) { Stop-WithError 'pass -Models (or set KALLBET_MODELS_DIR): the models directory.' }
        $localArgs = $toolArgs + @('--db', (Resolve-Path -LiteralPath $DbPath).Path, '--models', $Models)
        $lines = & $Binary @localArgs
    }
    else {
        if (-not $SshHost) { Stop-WithError 'pass -SshHost or set KALLBET_SSH_HOST.' }
        $sshArgs = @('-T', '-o', 'BatchMode=yes')
        if ($SshKey) {
            if (-not (Test-Path -LiteralPath $SshKey)) { Stop-WithError 'the ssh key file (-SshKey / KALLBET_SSH_KEY) does not exist.' }
            $sshArgs += @('-i', $SshKey, '-o', 'IdentitiesOnly=yes')
        }
        if ($KnownHosts) {
            if (-not (Test-Path -LiteralPath $KnownHosts)) { Stop-WithError 'the known-hosts file (-KnownHosts / KALLBET_SSH_KNOWN_HOSTS) does not exist.' }
            $sshArgs += @('-o', "UserKnownHostsFile=$KnownHosts", '-o', 'StrictHostKeyChecking=yes')
        }
        $remote = "cd '$RemoteDir' && docker compose --profile sidecar exec -T sidecar kallbet-ai " + ($toolArgs -join ' ')
        $lines = & ssh @sshArgs $SshHost $remote
    }
    $code = $LASTEXITCODE
}
finally {
    [Console]::OutputEncoding = $previousEncoding
}

if ($code -ne 0) { Stop-WithError "kallbet-ai forecast failed (exit $code); its message is above." }
$text = ($lines | Out-String)
if ($Json) {
    Write-Output $text.Trim()
    exit 0
}
try {
    $report = $text | ConvertFrom-Json
}
catch {
    Stop-WithError 'the tool did not print JSON (an older kallbet-ai without `forecast`? see docs/sidecar.md).'
}

function Format-Cell([string]$Text, [int]$Width) {
    if ($null -eq $Text) { $Text = '' }
    if ($Text.Length -gt $Width) { $Text = $Text.Substring(0, $Width - 1) + '~' }
    return $Text.PadRight($Width)
}

function ConvertTo-LocalTime($Value) {
    if ($Value -is [DateTime]) { return $Value.ToLocalTime() }
    return [DateTimeOffset]::Parse([string]$Value, [Globalization.CultureInfo]::InvariantCulture).LocalDateTime
}

$version = $report.model_version
if (-not $version) { $version = 'no model loaded' }
Write-Host ("Forecast {0} ({1}), {2} Match(es); times in {3}" -f $report.variant, $version, @($report.matches).Count, [TimeZoneInfo]::Local.StandardName) -ForegroundColor Cyan
foreach ($note in @($report.model_notes)) {
    if ($note) { Write-Host "model note: $note" -ForegroundColor DarkYellow }
}
if (@($report.matches).Count -eq 0) {
    Write-Host 'No upcoming Match with both teams known.' -ForegroundColor DarkGray
    exit 0
}

$widths = @{ Time = 15; Match = 32; Pick = 24; Flag = 16; Score = 9 }
Write-Host ((Format-Cell 'Time' $widths.Time) + ' ' + (Format-Cell 'Match' $widths.Match) + ' ' + (Format-Cell 'Pick' $widths.Pick) + ' ' + (Format-Cell 'Flag' $widths.Flag) + ' ' + (Format-Cell 'Score' $widths.Score) + ' MVP (top-3)') -ForegroundColor White

foreach ($m in @($report.matches)) {
    $time = (ConvertTo-LocalTime $m.start).ToString('ddd dd.MM HH:mm', [Globalization.CultureInfo]::InvariantCulture)
    $format = $m.format
    if (-not $m.format_known) { $format = "$format?" }
    Write-Host (Format-Cell $time $widths.Time) -NoNewline
    Write-Host ' ' -NoNewline
    Write-Host (Format-Cell ("{0} vs {1} {2}" -f $m.team_a, $m.team_b, $format) $widths.Match) -NoNewline
    Write-Host ' ' -NoNewline

    if ($null -ne $m.pick) {
        $pct = [Math]::Round([double]$m.p_pick * 100)
        $pickColor = 'Yellow'
        if ($pct -ge 65) { $pickColor = 'Green' }
        if ($m.near_coin_flip) { $pickColor = 'Magenta' }
        Write-Host (Format-Cell ("{0} {1}%" -f $m.pick, $pct) $widths.Pick) -NoNewline -ForegroundColor $pickColor
    }
    else {
        Write-Host (Format-Cell 'no forecast' $widths.Pick) -NoNewline -ForegroundColor DarkGray
    }
    Write-Host ' ' -NoNewline

    $flag = ''
    $flagColor = 'Gray'
    if ($m.near_coin_flip) { $flag = 'coin flip'; $flagColor = 'Magenta' }
    if ($m.source -ne 'forecaster') {
        if ($flag) { $flag = "$flag,$($m.source)" } else { $flag = $m.source }
        $flagColor = 'DarkYellow'
    }
    if ($m.stale) { if ($flag) { $flag = "$flag,stale" } else { $flag = 'stale' } }
    Write-Host (Format-Cell $flag $widths.Flag) -NoNewline -ForegroundColor $flagColor
    Write-Host ' ' -NoNewline

    $score = '-'
    if ($null -ne $m.score) { $score = "{0} {1}%" -f $m.score.label, [Math]::Round([double]$m.score.probability * 100) }
    Write-Host (Format-Cell $score $widths.Score) -NoNewline
    Write-Host ' ' -NoNewline

    if ($null -eq $m.mvp) {
        Write-Host '-' -ForegroundColor DarkGray
    }
    elseif ($m.mvp.status -ne 'ok') {
        Write-Host 'no lineup data' -ForegroundColor DarkGray
    }
    else {
        $top = @($m.mvp.top)
        Write-Host $top[0].nickname -NoNewline -ForegroundColor Green
        if ($top.Count -gt 1) {
            $rest = ($top | Select-Object -Skip 1 | ForEach-Object { $_.nickname }) -join ', '
            Write-Host " ($rest)" -ForegroundColor Gray
        }
        else {
            Write-Host ''
        }
    }
}

Write-Host 'coin flip = max(p, 1-p) < 55%: take the underdog there only while behind the League leader.' -ForegroundColor DarkGray
foreach ($m in @($report.matches)) {
    if ($null -ne $m.fallback) {
        Write-Host ("{0} vs {1}: {2} decided ({3})" -f $m.team_a, $m.team_b, $m.source, $m.fallback.reason) -ForegroundColor DarkYellow
    }
}
