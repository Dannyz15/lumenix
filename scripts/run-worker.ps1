<#
.SYNOPSIS
  Start (or resume) an AI coding worker (opencode) on one GitHub issue.

.EXAMPLE
  ./scripts/run-worker.ps1 -Issue 12 -Worker deepseek
  ./scripts/run-worker.ps1 -Issue 12 -Worker glm -Extra "Reviewer feedback: rename X to Y."
  ./scripts/run-worker.ps1 -Issue 12 -Worker glm -Resume

.NOTES
  A new run uses its own git worktree and branch (issue-<n>), so several workers
  can run in parallel. The worker opens a PR; it never merges.

  -Resume continues an interrupted worker (e.g. after a usage limit): it reuses
  the existing worktree of branch issue-<n> and the last opencode session from
  .worker-logs/, so the worker keeps its context and its uncommitted work.

  The output (JSON) is saved to .worker-logs/ for the maintainer's records.
#>
param(
    [Parameter(Mandatory)] [int] $Issue,
    [Parameter(Mandatory)] [ValidateSet('deepseek', 'glm', 'deepseek-pro', 'glm-flash')] [string] $Worker,
    [string] $Extra = '',
    [switch] $Resume
)

$ErrorActionPreference = 'Stop'

# One place to change models. DeepSeek V4.1 Flash 1017 at max effort is the main worker
# (verified: opencode-go/deepseek-v4.1-flash with variant "max" = "DeepSeek V4.1 Flash 1017").
$Models = @{
    'deepseek'     = 'opencode-go/deepseek-v4.1-flash#max'
    'glm'          = 'opencode-go/glm-5.4'
    'deepseek-pro' = 'opencode-go/deepseek-v4-pro'
    'glm-flash'    = 'opencode-go/glm-5.3'
}
$Model = $Models[$Worker]

$Root = (git rev-parse --show-toplevel).Trim()
$LogDir = Join-Path $Root '.worker-logs'
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$Stamp = Get-Date -Format 'yyyy-MM-dd_HHmm'

if ($Resume) {
    # Find the existing worktree of branch issue-<n>.
    $Worktree = $null
    $current = $null
    foreach ($line in (git worktree list --porcelain)) {
        if ($line -like 'worktree *') { $current = $line.Substring(9) }
        elseif ($line -eq "branch refs/heads/issue-$Issue") { $Worktree = $current }
    }
    if (-not $Worktree) { throw "No worktree found for branch issue-$Issue. Start a new run without -Resume." }

    # Find the last opencode session for this issue.
    $LastLog = Get-ChildItem $LogDir -Filter "*issue-$Issue *.jsonl" | Sort-Object LastWriteTime | Select-Object -Last 1
    $Session = $null
    if ($LastLog) {
        $m = Select-String -Path $LastLog.FullName -Pattern '"sessionID":"(ses_[A-Za-z0-9]+)"' | Select-Object -First 1
        if ($m) { $Session = $m.Matches[0].Groups[1].Value }
    }

    $Prompt = @"
You were interrupted (usage limit) while working on GitHub issue #$Issue. Your partial work is still here, uncommitted, in this directory (branch issue-$Issue).
Continue from where you stopped: re-read AGENTS.md and the issue if needed, run the quality gates, fix every remaining error, then commit, push branch issue-$Issue and open the PR exactly as originally instructed (body contains "Closes #$Issue"). Do NOT merge. Print the PR URL as the last line.
$Extra
"@
    $Log = Join-Path $LogDir "$Stamp issue-$Issue $Worker resume.jsonl"
    Write-Host "Lumenix worker (resume): issue #$Issue -> $Model"
    Write-Host "Worktree: $Worktree"
    Write-Host "Session: $(if ($Session) { $Session } else { '(new session)' })"
    Write-Host "Log: $Log"

    $sessionArgs = @()
    if ($Session) { $sessionArgs = @('--session', $Session) }

    Push-Location $Worktree
    try {
        # --standalone: a private OpenCode server that ends with this process,
        # so stopping the worker also stops its session.
        opencode run --standalone @sessionArgs `
            --model $Model `
            --auto `
            --archived `
            --title "Lumenix issue #$Issue ($Worker, resumed)" `
            --format json `
            $Prompt | Tee-Object -FilePath $Log
        $Exit = $LASTEXITCODE
    }
    finally {
        Pop-Location
    }
}
else {
    $PromptPath = Join-Path $Root 'scripts/worker-prompt.md'
    $Prompt = (Get-Content $PromptPath -Raw).Replace('{{ISSUE}}', "$Issue").Replace('{{EXTRA}}', $Extra)
    $Log = Join-Path $LogDir "$Stamp issue-$Issue $Worker.jsonl"

    Write-Host "Lumenix worker: issue #$Issue -> $Model"
    Write-Host "Log: $Log"

    # --standalone: a private OpenCode server that ends with this process,
    # so stopping the worker also stops its session.
    opencode run --standalone `
        --worktree "issue-$Issue" `
        --model $Model `
        --auto `
        --archived `
        --title "Lumenix issue #$Issue ($Worker)" `
        --format json `
        $Prompt | Tee-Object -FilePath $Log
    $Exit = $LASTEXITCODE
}

Write-Host "Worker finished with exit code $Exit"

# Usage-limit hint: opencode reports it as an error event in the log.
if ($Exit -ne 0 -and (Select-String -Path $Log -Pattern 'usage limit' -Quiet)) {
    Write-Host "Stopped by the OpenCode usage limit. Resume later with: ./scripts/run-worker.ps1 -Issue $Issue -Worker $Worker -Resume"
}

# Optional: update the local Obsidian project tracker if the sync script exists (local only).
$Sync = Join-Path $Root '.claude/hooks/vault_sync.py'
if (Test-Path $Sync) {
    python $Sync worker --issue $Issue --worker $Worker --model $Model --log $Log
}

exit $Exit
