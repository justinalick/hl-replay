# Sourced by the study runners (scripts/*_run.sh). Ties an output directory to
# the code and inputs that wrote it, so a rerun after a fix can never mix old
# and new hours.
#
#   claim_out_dir <out dir> <repo> <binary> <mirror dir> <example name>
#
# Writes <out>/run_manifest.txt on first use: the git commit and tree, the
# SHA-256 of the study binary and of the mirror's manifest, and the example
# name. A later call on the same directory resumes only if all of those match.
# It refuses a directory that holds results but no manifest (written by a
# runner older than 0.4.0) and a directory whose manifest differs: rerun into
# a fresh directory instead. A dirty work tree is refused too, because its
# tree hash would not say what ran; set HLR_ALLOW_DIRTY=1 to run anyway (the
# manifest then records dirty: true and a later resume must also be dirty).
claim_out_dir() {
  local out=$1 repo=$2 bin=$3 mirror=$4 example=$5
  local dirty=false
  if [ -n "$(git -C "$repo" status --porcelain --untracked-files=no)" ]; then
    if [ "${HLR_ALLOW_DIRTY:-0}" != 1 ]; then
      echo "refusing to run: $repo has uncommitted changes (set HLR_ALLOW_DIRTY=1 to override)" >&2
      return 1
    fi
    dirty=true
  fi
  local want
  want=$(python3 - "$repo" "$bin" "$mirror" "$example" "$dirty" <<'PY'
import hashlib, json, os, subprocess, sys
repo, binary, mirror, example, dirty = sys.argv[1:]
def sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()
git = lambda *a: subprocess.check_output(["git", "-C", repo, *a], text=True).strip()
mirror_manifest = os.path.join(mirror, "book_diffs.manifest.json")
print(json.dumps({
    "example": example,
    "git_commit": git("rev-parse", "HEAD"),
    "git_tree": git("rev-parse", "HEAD^{tree}"),
    "dirty": dirty == "true",
    "binary_sha256": sha(binary),
    "mirror_manifest_sha256": sha(mirror_manifest),
}, indent=1, sort_keys=True))
PY
  ) || return 1
  local manifest="$out/run_manifest.txt"
  if [ -e "$manifest" ]; then
    if [ "$(cat "$manifest")" != "$want" ]; then
      echo "refusing to resume: $manifest was written by other code or inputs; use a fresh out dir" >&2
      diff <(cat "$manifest") <(echo "$want") >&2 || true
      return 1
    fi
    return 0
  fi
  if [ -n "$(find "$out" -maxdepth 1 -type f \( -name '*.json' -o -name '*.csv.gz' \) -print -quit 2>/dev/null)" ]; then
    echo "refusing to run: $out holds results but no run_manifest.txt; use a fresh out dir" >&2
    return 1
  fi
  mkdir -p "$out"
  echo "$want" > "$manifest"
}
