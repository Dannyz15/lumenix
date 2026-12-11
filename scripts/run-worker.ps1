<#
.SYNOPSIS
  Start an AI coding worker (opencode) on one GitHub issue.

.EXAMPLE
  ./scripts/run-worker.ps1 -Issue 12 -Worker deepseek
  ./scripts/run-worker.ps1 -Issue 12 -Worker glm -Extra "Reviewer feedback: rename X to Y."

.NOTES
  Each run uses its own git worktree and branch (issue-<n>), so several workers
  can run in parallel. The worker opens a PR; it never merges. The output (JSON)
  is saved to .worker-logs/ for the maintainer's records.
#>
param(
    [Parameter(Mandatory)] [int] $Issue,
    [Parameter(Mandatory)] [ValidateSet('deepseek', 'glm', 'deepseek-pro', 'glm-flash')] [string] $Worker,
    [string] $Extra = ''
)

$ErrorActionPreference = 'Stop'

# One place to change models. DeepSeek V4.1 Flash 1017 at max effort is the main worker.
# Confirm the exact variant name with `opencode models` / the dry-run before relying on it.
$Models = @{
    'deepseek'     = 'opencode-go/deepseek-v4.1-flash#max'
    'glm'          = 'opencode-go/glm-5.4'
    'deepseek-pro' = 'opencode-go/deepseek-v4-pro'
    'glm-flash'    = 'opencode-go/glm-5.3'
}
$Model = $Models[$Worker]

$Root = (git rev-parse --show-toplevel).Trim()
$PromptPath = Join-Path $Root 'scripts/worker-prompt.md'
$Prompt = (Get-Content $PromptPath -Raw).Replace('{{ISSUE}}', "$Issue").Replace('{{EXTRA}}', $Extra)

$LogDir = Join-Path $Root '.worker-logs'
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$Stamp = Get-Date -Format 'yyyy-MM-dd_HHmm'
$Log = Join-Path $LogDir "$Stamp issue-$Issue $Worker.jsonl"

Write-Host "Lumenix worker: issue #$Issue -> $Model"
Write-Host "Log: $Log"

opencode run `
    --worktree "issue-$Issue" `
    --model $Model `
    --auto `
    --archived `
    --title "Lumenix issue #$Issue ($Worker)" `
    --format json `
    $Prompt | Tee-Object -FilePath $Log

$Exit = $LASTEXITCODE
Write-Host "Worker finished with exit code $Exit"

# Optional: update the local Obsidian project tracker if the sync script exists (local only).
$Sync = Join-Path $Root '.claude/hooks/vault_sync.py'
if (Test-Path $Sync) {
    python $Sync worker --issue $Issue --worker $Worker --model $Model --log $Log
}

exit $Exit
