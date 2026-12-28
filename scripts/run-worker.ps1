<#
.SYNOPSIS
  Start (or resume) an AI coding worker (Google Antigravity CLI, "agy") on one GitHub issue.

.EXAMPLE
  ./scripts/run-worker.ps1 -Issue 12
  ./scripts/run-worker.ps1 -Issue 12 -Extra "Only change the Settings window."
  ./scripts/run-worker.ps1 -Issue 12 -Resume -Extra "Reviewer feedback: rename X to Y."

.NOTES
  Needs the official Antigravity CLI, signed in once with an interactive `agy` session.

  A new run uses its own git worktree and branch (issue-<n>) from origin/main, so
  several workers can run in parallel. The worker opens a PR; it never merges:
  scripts/worker-settings.json blocks merging, releasing and pushing to main.

  -Resume continues an interrupted worker (e.g. after a usage limit): it reuses
  the worktree of branch issue-<n> and the last conversation from .worker-logs/,
  so the worker keeps its context and its uncommitted work.

  The output (JSON lines) is saved to .worker-logs/ for the maintainer's records.
#>
param(
    [Parameter(Mandatory)] [int] $Issue,
    [string] $Model = 'gemini-helium-xhigh', # `agy models` lists the others
    [string] $Extra = '',
    [switch] $Resume
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new()

$Worker = 'antigravity'
$Branch = "issue-$Issue"
$Root = (git rev-parse --show-toplevel).Trim()
$Settings = Join-Path $Root 'scripts/worker-settings.json'
$LogDir = Join-Path $Root '.worker-logs'
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$Stamp = Get-Date -Format 'yyyy-MM-dd_HHmm'

# Find the existing worktree of branch issue-<n>, if there is one.
$Worktree = $null
$current = $null
foreach ($line in (git worktree list --porcelain)) {
    if ($line -like 'worktree *') { $current = $line.Substring(9) }
    elseif ($line -eq "branch refs/heads/$Branch") { $Worktree = $current }
}

$ConversationArgs = @()
if ($Resume) {
    if (-not $Worktree) { throw "No worktree found for branch $Branch. Start a new run without -Resume." }

    # Find the last conversation for this issue.
    $LastLog = Get-ChildItem $LogDir -Filter "*issue-$Issue $Worker*.jsonl" | Sort-Object LastWriteTime | Select-Object -Last 1
    if ($LastLog) {
        $m = Select-String -Path $LastLog.FullName -Pattern '"conversation_id":"([0-9a-f-]{36})"' | Select-Object -First 1
        if ($m) { $ConversationArgs = @('--conversation', $m.Matches[0].Groups[1].Value) }
    }

    $Prompt = @"
Continue your work on GitHub issue #$Issue. You were interrupted, or the maintainer has feedback (see below). Your earlier work is still in this directory (branch $Branch), and some of it may be uncommitted.
Re-read AGENTS.md and the issue if needed, run the quality gates, fix every remaining error, then commit and push branch $Branch. Open the PR if there is none yet, exactly as originally instructed (body contains "Closes #$Issue"). Do NOT merge. Print the PR URL as the last line.
$Extra
"@
    $Log = Join-Path $LogDir "$Stamp issue-$Issue $Worker resume.jsonl"
}
else {
    if ($Worktree) { throw "Branch $Branch already has a worktree ($Worktree). Use -Resume, or remove it first." }

    $PromptPath = Join-Path $Root 'scripts/worker-prompt.md'
    $Prompt = (Get-Content $PromptPath -Raw).Replace('{{ISSUE}}', "$Issue").Replace('{{EXTRA}}', $Extra)
    $Log = Join-Path $LogDir "$Stamp issue-$Issue $Worker.jsonl"

    $Worktree = Join-Path $HOME ".lumenix-worktrees/$Branch"
    git fetch --quiet origin main
    if ($LASTEXITCODE -ne 0) { throw 'git fetch failed.' }
    git worktree add --quiet --no-track -b $Branch $Worktree origin/main
    if ($LASTEXITCODE -ne 0) { throw "Could not create the worktree for $Branch." }
}

Write-Host "Lumenix worker$(if ($Resume) { ' (resume)' }): issue #$Issue -> $Model"
Write-Host "Worktree: $Worktree"
Write-Host "Conversation: $(if ($ConversationArgs) { $ConversationArgs[1] } else { '(new)' })"
Write-Host "Log: $Log"

Push-Location $Worktree
try {
    # --no-server: the agent runs inside this process, so stopping the process stops the worker.
    # Nobody can answer permission prompts here, so they are skipped; the deny rules
    # in worker-settings.json still apply.
    $null | agy --print $Prompt @ConversationArgs `
        --model $Model `
        --settings $Settings `
        --dangerously-skip-permissions `
        --no-server `
        --output-format stream-json | Tee-Object -FilePath $Log
    $Exit = $LASTEXITCODE
}
finally {
    Pop-Location
}

# agy can exit with 0 although the run did not succeed, so read the final result too.
$Result = $null
$last = Select-String -Path $Log -Pattern '"event":"result"' | Select-Object -Last 1
if ($last) { $Result = ($last.Line | ConvertFrom-Json).result }
if ($Result.status -ne 'SUCCESS') {
    if ($Exit -eq 0) { $Exit = 1 }
    Write-Host "Worker did not succeed: $(if ($Result) { "$($Result.status) $($Result.error)" } else { 'no result in the log' })"
    Write-Host "Check the quota with: agy usage. Continue later with: ./scripts/run-worker.ps1 -Issue $Issue -Resume"
}
Write-Host "Worker finished with exit code $Exit"

# Optional: update the local Obsidian project tracker if the sync script exists (local only).
$Sync = Join-Path $Root '.claude/hooks/vault_sync.py'
if (Test-Path $Sync) {
    python $Sync worker --issue $Issue --worker $Worker --model $Model --log $Log
}

exit $Exit
