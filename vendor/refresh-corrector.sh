#!/usr/bin/env bash
# Refreshes the vendored copy of the corrector. IP-29, decision D29-22; IP-28, phase L1.
#
#   refresh-corrector.sh --tag corrector-v0.1.0-rc.1 [--repo URL_OR_PATH]
#       Copies the tree of a RELEASED corrector tag into vendor/tmscanfieldcorrector/ and writes its record. This is the only step that needs read access to the
#       (private) corrector repository: whoever runs it needs that access; the library's CI and Vision never do.
#   refresh-corrector.sh --provisional --from DIR --source-commit SHA
#       Copies a snapshot tree made by the corrector's own make-apply-snapshot.sh that is NOT a release yet. The record says `provisional`, and the guard test
#       (rust/testkit/tests/vendored_corrector.rs) refuses to pass until a released tag replaces it, so a provisional copy can never be merged.
#
# The copy is VERBATIM: nothing in it is ever edited here. Beside it are two files that this script writes and nobody edits: vendor/tmscanfieldcorrector.SHA256SUMS (the
# SHA-256 of every file in the copy, in the format `sha256sum -c` reads) and vendor/tmscanfieldcorrector.vendored (where it came from). The guard test holds the copy to them.
# After a refresh: read the diff, run `cargo test --locked --workspace`, and commit the copy, its two files and the Cargo.lock change together.
#
# The checks of the tree below (what a snapshot may hold) repeat those of the corrector's own script on purpose: the library must not depend on the corrector's scripts.
set -euo pipefail

REPO_DEFAULT="https://github.com/Trusted-Metal/tmScanfieldCorrector"

fail() {
  echo "refresh-corrector: $*" >&2
  exit 1
}

root="$(git rev-parse --show-toplevel 2>/dev/null)" || fail "run it inside the library's repository"
dest="$root/vendor/tmscanfieldcorrector"
record="$root/vendor/tmscanfieldcorrector.vendored"
sums="$root/vendor/tmscanfieldcorrector.SHA256SUMS"

tag="" repo="$REPO_DEFAULT" provisional=0 from="" source_commit=""
while [ $# -gt 0 ]; do
  case "$1" in
    --tag) tag="${2:?--tag needs a tag name}"; shift 2 ;;
    --repo) repo="${2:?--repo needs a URL or a path}"; shift 2 ;;
    --provisional) provisional=1; shift ;;
    --from) from="${2:?--from needs a directory}"; shift 2 ;;
    --source-commit) source_commit="${2:?--source-commit needs a commit}"; shift 2 ;;
    *) fail "unknown argument: $1" ;;
  esac
done
if [ "$provisional" -eq 1 ]; then
  { [ -n "$from" ] && [ -n "$source_commit" ] && [ -z "$tag" ]; } || fail "usage: refresh-corrector.sh --provisional --from DIR --source-commit SHA"
  [ -d "$from" ] || fail "no such directory: $from"
else
  [ -n "$tag" ] || fail "usage: refresh-corrector.sh --tag corrector-v<version> [--repo URL_OR_PATH]  |  --provisional --from DIR --source-commit SHA"
  [ -z "$from" ] || fail "--from is for --provisional only"
fi

# What a snapshot may hold: only these top-level entries, only regular files and directories, no workspace section, a lock without a git source or the GUI.
check_tree() {
  local dir="$1" entry name special
  while IFS= read -r entry; do
    name="$(basename "$entry")"
    case "$name" in
      Cargo.toml | Cargo.lock | LICENSE | src | tests | docs) ;;
      *) fail "$dir holds $name, which is not part of an apply-only snapshot" ;;
    esac
  done < <(find "$dir" -mindepth 1 -maxdepth 1 | LC_ALL=C sort)
  special="$(cd "$dir" && find . ! -type f ! -type d | sed 's|^\./||' | LC_ALL=C sort)"
  [ -z "$special" ] || fail "symbolic links or other special files in the snapshot: $special"
  for need in Cargo.toml Cargo.lock src; do
    [ -e "$dir/$need" ] || fail "the snapshot has no $need"
  done
  # a release carries the licence it is under (a provisional copy, taken before the corrector had one, may not)
  if [ "$status" = released ]; then [ -f "$dir/LICENSE" ] || fail "the release has no LICENSE: the licence it is under must travel with it"; fi
  if grep -Eq '^[[:blank:]]*\[[[:blank:]]*workspace' "$dir/Cargo.toml"; then fail "the snapshot's Cargo.toml still has a [workspace] section"; fi
  if grep -Eq '^source = "git\+|^name = "correction_builder"' "$dir/Cargo.lock"; then fail "the snapshot's Cargo.lock names a git source or the GUI"; fi
  # The C interface is not part of a release (corrector decision D29-32, from 0.1.0-rc.2): it holds all of the crate's `unsafe` code, the library never calls it, and a code scanner reads the
  # vendored copy. The corrector's own check refuses it too, and this repeats that check on purpose (the library must not depend on the corrector's scripts). TOML allows blanks and tabs before
  # a key or a table header, around `=` and inside `[[ ]]`, and a key may be quoted or dotted, so the patterns allow all of them; a comment (it starts with `#`) is not matched.
  if [ -e "$dir/src/ffi.rs" ] || [ -e "$dir/tests/ffi.rs" ]; then fail "the snapshot still holds the C interface (src/ffi.rs or tests/ffi.rs): a corrector release leaves it out"; fi
  c_interface_in_manifest="^[[:blank:]]*(features[[:blank:]]*\.[[:blank:]]*)?(ffi|\"ffi\"|'ffi')[[:blank:]]*=|cdylib|^[[:blank:]]*\[\[[[:blank:]]*test[[:blank:]]*\]\]"
  if grep -Eq "$c_interface_in_manifest" "$dir/Cargo.toml"; then
    fail "the snapshot's Cargo.toml still names the C interface (an ffi feature, a cdylib crate type or a [[test]] table): a corrector release leaves it out"
  fi
  if grep -rqE 'feature[[:blank:]]*=[[:blank:]]*"ffi"|mod[[:blank:]]+ffi\b' "$dir/src" "$dir/tests" 2>/dev/null; then
    fail "a source file of the snapshot still names the C interface (feature = \"ffi\" or mod ffi): a corrector release leaves it out"
  fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

if [ "$provisional" -eq 1 ]; then
  src="$from"
  snapshot_commit="" tree="" source_tag="" status="provisional" release_tag=""
else
  # core.autocrlf is switched off for this clone: with it on (the Windows default of Git for Windows) the checkout writes CRLF, and the sums below would be the hashes of files that no other
  # platform has (the repository stores LF, and .gitattributes keeps the copy LF on every checkout).
  git -c advice.detachedHead=false -c core.autocrlf=false clone --quiet --depth 1 --branch "$tag" "$repo" "$work/src" 2>&1 | sed 's/^/refresh-corrector: git: /' >&2 || true
  [ -d "$work/src/.git" ] || fail "could not clone tag $tag from $repo (does the tag exist, and do you have read access?)"
  # The copy must be the tag's files as the tag stores them, whatever the cause of a difference (a configuration, an attribute): compare each file with the blob that the tag holds.
  while IFS=$'\t' read -r meta path; do
    [ "$(git hash-object --no-filters -- "$work/src/$path")" = "${meta##* }" ] || fail "$path was not extracted as the tag stores it (is a line-ending conversion in effect? check core.autocrlf and gitattributes)"
  done < <(git -C "$work/src" ls-tree -r HEAD)
  snapshot_commit="$(git -C "$work/src" rev-parse HEAD)"
  tree="$(git -C "$work/src" rev-parse 'HEAD^{tree}')"
  body="$(git -C "$work/src" log -1 --format=%B)"
  source_tag="$(printf '%s\n' "$body" | sed -n 's/^Source-Tag: //p' | head -1)"
  source_commit="$(printf '%s\n' "$body" | sed -n 's/^Source-Commit: //p' | head -1)"
  { [ -n "$source_tag" ] && [ -n "$source_commit" ]; } || fail "the commit of $tag has no Source-Tag and Source-Commit: it is not a snapshot commit made by the corrector's commit-apply-snapshot.sh"
  rm -rf "$work/src/.git"
  src="$work/src"
  status="released" release_tag="$tag"
fi

check_tree "$src"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$src/Cargo.toml" | head -1)"
[ -n "$version" ] || fail "no version in the snapshot's Cargo.toml"
if [ "$status" = released ]; then
  [ "corrector-v$version" = "$tag" ] || fail "the tag is $tag but the crate's version is $version"
  [ "corrector-src-v$version" = "$source_tag" ] || fail "the source tag is $source_tag but the crate's version is $version"
fi

# the copy: replaced whole, so a file that the corrector dropped does not stay behind
rm -rf "$dest"
mkdir -p "$dest"
(cd "$src" && tar -cf - .) | (cd "$dest" && tar -xf -)

# the sums, in the format `sha256sum -c` reads (run from inside the copy: `cd vendor/tmscanfieldcorrector && sha256sum -c ../tmscanfieldcorrector.SHA256SUMS`)
# The `sed` writes one format on every platform: Git Bash's sha256sum marks a file as binary with `*`, Linux's does not, and the file must not differ by who ran the script.
(cd "$dest" && find . -type f | sed 's|^\./||' | LC_ALL=C sort | while IFS= read -r f; do sha256sum "$f"; done) | sed -E 's/^([0-9a-f]{64}) [* ]/\1  /' >"$sums"

cat >"$record" <<EOF
# Written by vendor/refresh-corrector.sh. Do not edit by hand: the guard test (rust/testkit/tests/vendored_corrector.rs) holds the copy to this record and to the sums beside it.
crate = "tmscanfieldcorrector"
version = "$version"
status = "$status"
repository = "$REPO_DEFAULT"
tag = "$release_tag"
snapshot_commit = "$snapshot_commit"
tree = "$tree"
source_tag = "$source_tag"
source_commit = "$source_commit"
EOF

echo "vendored: tmscanfieldcorrector $version ($status)"
[ "$status" = released ] && echo "  tag $tag, snapshot commit $snapshot_commit, source $source_tag at $source_commit"
[ "$status" = provisional ] && echo "  PROVISIONAL, from $from (source commit $source_commit): the guard test stays red until a released tag replaces it"
echo "  files: $(find "$dest" -type f | wc -l | tr -d ' ')"
echo "next: git diff --stat vendor; cargo test --locked --workspace; commit the copy, its two files and Cargo.lock together"
