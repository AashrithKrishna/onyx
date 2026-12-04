#!/bin/zsh
# Keeps Onyx's development clutter in check. Safe to run any time; run daily by
# ~/Library/LaunchAgents/io.github.aashrithkrishna.onyx.tidy.plist and after each merge.
# It only touches build output and helper worktrees whose branch is already merged.
set -u
ROOT=${0:A:h:h}
WT=${ROOT:h}/onyx-wt
LIMIT_GB=${ONYX_TIDY_TARGET_GB:-8}

size_gb() { du -sk "$1" 2>/dev/null | awk '{printf "%d", $1/1048576}'; }

# 1. Worktrees whose branch is merged into main: remove the folder and the branch.
cd "$ROOT" || exit 0
git worktree list --porcelain | awk '/^worktree /{print $2}' | while read -r dir; do
  [[ $dir == "$ROOT" ]] && continue
  branch=$(git -C "$dir" rev-parse --abbrev-ref HEAD 2>/dev/null) || continue
  if git merge-base --is-ancestor "$branch" main 2>/dev/null && [[ -z $(git -C "$dir" status --porcelain) ]]; then
    git worktree remove --force "$dir" && git branch -d -q "$branch" && echo "tidy: removed merged worktree $branch"
  fi
done
git worktree prune

# 2. Build folders: clean any over the limit; when the disk has 20 GB free or less, clean
# them all. A folder written in the last 15 minutes is a build in progress and is left alone.
free_gb=$(df -g / | awk 'NR==2{print $4}')
low=$(( free_gb <= ${ONYX_TIDY_MIN_FREE_GB:-20} ))
for t in "$ROOT/target" "$WT"/*/target(N); do
  [[ -d $t ]] || continue
  [[ -n $(find "$t" -maxdepth 2 -mmin -15 -print -quit 2>/dev/null) ]] && continue
  if (( low || $(size_gb "$t") >= LIMIT_GB )); then
    rm -rf "$t" && echo "tidy: cleaned $t"
  fi
done
# Low disk: also empty the compile cache and old scratch files.
if (( low )); then
  command -v sccache >/dev/null && { sccache --stop-server >/dev/null 2>&1; rm -rf ~/Library/Caches/Mozilla.sccache; }
  find /private/tmp/claude-$(id -u) -mindepth 1 -maxdepth 3 -mtime +1 -exec rm -rf {} + 2>/dev/null
  echo "tidy: disk was low (${free_gb} GB free), deep clean done"
fi

# 3. Leftover bundles (not ones built in the last hour: a helper may be using it) and
# Homebrew's download cache.
for d in "$WT"/*/dist(N); do
  [[ -n $(find "$d" -maxdepth 0 -mmin -60 -print -quit 2>/dev/null) ]] && continue
  rm -rf "$d"
done
command -v brew >/dev/null && brew cleanup -q >/dev/null 2>&1
exit 0
