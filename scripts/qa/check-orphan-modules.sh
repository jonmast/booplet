#!/usr/bin/env bash
# Every `.rs` under `crates/*/src` is declared by a `mod` item.
#
# The mechanical splits (booplet-wz9, booplet-8zm) moved inline `mod tests`
# blocks into files. A file that nothing declares is not compiled: the tests it
# holds silently leave the run (booplet-8zm moved `media_live/tests.rs` and the
# live-write suite dropped 17 tests while every gate stayed green). `cargo
# build` says nothing about a file it never sees, so this walks the module tree
# from the entry points and reports every source file left out.
#
# It is a text check (no cargo, no devshell). Entry points are `src/lib.rs`,
# `src/main.rs` and `src/bin/**`. Files brought in by `#[path = "…"]` or
# `include!` are not required to have a `mod` declaration, and comment text is
# ignored so a commented-out declaration does not count.
#
#   scripts/qa/check-orphan-modules.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

shopt -s nullglob globstar

# Print a Rust file with `//` and `/* … */` comments removed.
strip_comments() {
  awk '
    BEGIN { inblock = 0 }
    {
      line = $0
      if (inblock) {
        if (match(line, /\*\//)) { line = substr(line, RSTART + 2); inblock = 0 }
        else next
      }
      while (match(line, /\/\*/)) {
        pre = substr(line, 1, RSTART - 1)
        rest = substr(line, RSTART + 2)
        if (match(rest, /\*\//)) { line = pre substr(rest, RSTART + 2) }
        else { line = pre; inblock = 1; break }
      }
      sub(/\/\/.*/, "", line)
      print line
    }
  ' "$1"
}

# Print the names declared by `mod name;` items in a file.
mods_of() {
  strip_comments "$1" \
    | grep -oE '(^|[^A-Za-z0-9_])mod[[:space:]]+[A-Za-z_][A-Za-z0-9_]*[[:space:]]*;' \
    | sed -E 's/.*mod[[:space:]]+//; s/[[:space:]]*;//' \
    || true
}

# Print the literal targets of `#[path = "…"]` attributes and `include!`-family
# macros in a file.
refs_of() {
  local text
  text=$(strip_comments "$1")
  {
    printf '%s\n' "$text" | grep -oE '#\[path[[:space:]]*=[[:space:]]*"[^"]+"' || true
    printf '%s\n' "$text" | grep -oE 'include(_str|_bytes)?![[:space:]]*\([[:space:]]*"[^"]+"' || true
  } | sed -E 's/.*"([^"]+)".*/\1/' || true
}

# Absolute, normalised path for a possibly-missing file.
norm() { realpath -m -- "$1"; }

# The directory a file's child modules live in: `lib.rs`, `main.rs` and
# `mod.rs` own their own directory; `foo.rs` owns `foo/`.
mod_dir() {
  local f=$1 base
  base=$(basename "$f")
  case $base in
    lib.rs | main.rs | mod.rs) dirname "$f" ;;
    *) printf '%s/%s\n' "$(dirname "$f")" "${base%.rs}" ;;
  esac
}

declare -A seen=()
declare -A exempt=()

# Files an explicit path/include reference exempts from the `mod` rule. The
# value is resolved both against the declaring file's directory and its module
# directory: `#[path]` and `include!` differ there, and either spelling counts.
for f in crates/*/src/**/*.rs; do
  [[ -f $f ]] || continue
  while IFS= read -r ref; do
    [[ -n $ref ]] || continue
    for base in "$(dirname "$f")" "$(mod_dir "$f")"; do
      exempt[$(norm "$base/$ref")]=1
    done
  done < <(refs_of "$f")
done

queue=()
for f in crates/*/src/lib.rs crates/*/src/main.rs \
  crates/*/src/bin/*.rs crates/*/src/bin/*/main.rs; do
  [[ -f $f ]] && queue+=("$f")
done

while ((${#queue[@]} > 0)); do
  f=${queue[0]}
  queue=("${queue[@]:1}")
  f=$(norm "$f")
  [[ -n ${seen[$f]:-} ]] && continue
  [[ -f $f ]] || continue
  seen[$f]=1
  md=$(mod_dir "$f")
  while IFS= read -r name; do
    [[ -n $name ]] || continue
    for cand in "$md/$name.rs" "$md/$name/mod.rs"; do
      [[ -f $cand ]] && queue+=("$cand")
    done
  done < <(mods_of "$f")
done

orphans=()
for f in crates/*/src/**/*.rs; do
  [[ -f $f ]] || continue
  p=$(norm "$f")
  [[ -n ${seen[$p]:-} ]] && continue
  [[ -n ${exempt[$p]:-} ]] && continue
  orphans+=("$f")
done

if ((${#orphans[@]} > 0)); then
  echo "check-orphan-modules: a source file is not declared by any \`mod\`" >&2
  echo "  nothing compiles it: declare it (with the right #[cfg]) in its parent module" >&2
  printf '  %s\n' "${orphans[@]}" >&2
  exit 1
fi

echo "check-orphan-modules: OK (every crates/*/src file is reachable from a mod)"
