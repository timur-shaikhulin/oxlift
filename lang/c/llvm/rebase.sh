#!/bin/bash
# Moves oxlift's LLVM branch (oxlift-rust) onto a newer upstream LLVM, with
# no upstream history (D15). The branch's repository has:
#   main         one commit per upstream version taken: "LLVM main at <commit>",
#                that commit's tree without .github/ (upstream's CI: it
#                cannot run there, and GitHub refuses to take workflow files
#                without a further token scope), without its history;
#   oxlift-rust  oxlift's commits on top of main's tip.
# Steps:
#   1. fetch upstream's commit (default: the tip of its main), depth 1;
#   2. a snapshot commit of its tree (less .github/) on top of main;
#   3. git rebase --onto: oxlift's commits only, onto the snapshot;
#   4. main moved to the snapshot; LLVM_COMMIT in toolchain.lock;
#      lang/c/llvm/oxlift-clang.patch regenerated.
# A conflict in 3 stops the script: resolve it, `git rebase --continue` in
# $LLVM_SRC until it finishes, then `lang/c/llvm/rebase.sh --finish`.
# The rebase changes the sources: never while gates run. Afterwards:
# lang/c/llvm/setup.sh (rebuild), core/check_toolchain.sh, ./oxlift test,
# then push: git -C $LLVM_SRC push oxlift main; git push -f oxlift oxlift-rust.
# Usage: lang/c/llvm/rebase.sh [UPSTREAM_COMMIT | --finish]
set -euo pipefail
here=$(cd "$(dirname "$0")/../../.." && pwd)
. "$here/core/env.sh"
g() { git -C "$LLVM_SRC" "$@"; }
pending=$(g rev-parse --git-dir)/oxlift-rebase   # (the snapshot being moved to)
upstream=https://github.com/llvm/llvm-project
die() { echo "llvm_rebase: $*" >&2; exit 1; }

finish() {
  local snap new
  snap=$(cat "$pending")
  new=$(g log -1 --format=%B "$snap" | sed -n '1s/^LLVM main at \([0-9a-f]\{40\}\)$/\1/p')
  [ -n "$new" ] || die "$snap is not a snapshot commit"
  g merge-base --is-ancestor "$snap" oxlift-rust || die "oxlift-rust is not on $snap yet (rebase unfinished?)"
  g update-ref -m "llvm_rebase: snapshot of $new" refs/heads/main "$snap"
  sed -i -E "s|^LLVM_COMMIT=[0-9a-f]{40}( +# llvm/llvm-project main, ).*|LLVM_COMMIT=$new\\1$(g log -1 --format=%cs "$snap") ($(major "$snap")-dev)|" "$here/toolchain.lock"
  g diff "$snap" oxlift-rust > "$here/lang/c/llvm/oxlift-clang.patch"
  rm -f "$pending"
  echo "oxlift-rust is on LLVM $new; toolchain.lock and the patch updated."
  echo "next: lang/c/llvm/setup.sh; core/check_toolchain.sh; ./oxlift test; push (see this script's header)"
}
# A commit's tree without .github/ (oxlift's commits never touch it).
strip() { g ls-tree "$1^{tree}" | grep -vP '\t\.github$' | g mktree; }
major() { g show "$1:cmake/Modules/LLVMVersion.cmake" | sed -nE 's/.*set\(LLVM_VERSION_MAJOR ([0-9]+)\).*/\1/p' | head -1; }

if [ "${1:-}" = --finish ]; then finish; exit 0; fi
[ ! -e "$pending" ] || die "a rebase is pending ($(cat "$pending")): finish it (--finish) or remove $pending"
[ "$(g rev-parse --abbrev-ref HEAD)" = oxlift-rust ] || die "$LLVM_SRC is not on the branch oxlift-rust"
[ -z "$(g status --porcelain --untracked-files=no)" ] || die "$LLVM_SRC has uncommitted changes"
base=$(g rev-parse main)
g merge-base --is-ancestor "$base" oxlift-rust || die "oxlift-rust is not on main"
g fetch -q --depth 1 "$upstream" "${1:-main}"
new=$(g rev-parse FETCH_HEAD)
tree=$(strip "$new")
[ "$tree" != "$(g rev-parse "$base^{tree}")" ] || { echo "already on $new's tree"; exit 0; }
# The snapshot: upstream's tree (less .github/), author and date (the same commit from the
# same upstream commit and main, on any machine).
d=$(g log -1 --format=%cI "$new")
snap=$(GIT_AUTHOR_NAME=oxlift GIT_AUTHOR_EMAIL=oxlift@localhost GIT_AUTHOR_DATE=$d \
       GIT_COMMITTER_NAME=oxlift GIT_COMMITTER_EMAIL=oxlift@localhost GIT_COMMITTER_DATE=$d \
       g commit-tree "$tree" -p "$base" -m "LLVM main at $new

The tree of llvm/llvm-project's commit $new
($(g log -1 --format='%ci: %s' "$new")), without its history
and without .github/ (upstream's CI, which cannot run here).
Each later update from upstream is one commit like this on top
(oxlift's lang/c/llvm/rebase.sh).")
echo "$snap" > "$pending"
echo "rebasing $(g rev-list --count "$base"..oxlift-rust) commits onto LLVM $new"
g rebase -q --onto "$snap" "$base" oxlift-rust ||
  die "stopped on a conflict: resolve it in $LLVM_SRC, git rebase --continue, then lang/c/llvm/rebase.sh --finish"
finish
