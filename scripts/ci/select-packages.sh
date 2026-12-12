#!/usr/bin/env bash

select_rust_scope() {
  local base="$1" head="$2" path
  local changed=()
  local -A crates=()
  mapfile -d '' -t changed < <(git diff --no-ext-diff --no-renames --name-only -z "$base" "$head" --) || return
  wait "$!" || return
  for path in "${changed[@]}"; do
    case "$path" in
      README.md | CHANGELOG.md | AGENTS.md | LICENSE | docs/*.md) continue ;;
      */Cargo.toml) printf 'all\n'; return ;;
      */*)
        local directory="${path%%/*}"
        if [[ "$directory" != none && "$directory" =~ ^[a-zA-Z0-9_][a-zA-Z0-9_-]*$ && -f "$directory/Cargo.toml" ]]; then
          crates["$directory"]=1
          continue
        fi
        ;;
    esac
    printf 'all\n'
    return
  done
  if (( ${#crates[@]} )); then
    printf '%s\n' "${!crates[*]}"
  else
    printf 'none\n'
  fi
}

resolve_rust_packages() {
  if [[ "$1" == all ]]; then
    printf 'all\n'
    return
  fi
  local metadata
  local -a crates
  read -r -a crates <<< "$1"
  metadata="$(cargo metadata --offline --locked --no-deps --format-version 1)" || return
  printf '%s' "$metadata" | python3 -I -c '
import json
from pathlib import Path
import sys
metadata = json.load(sys.stdin)
root = Path(metadata["workspace_root"])
packages = metadata["packages"]
names = {Path(package["manifest_path"]).parent: package["name"] for package in packages}
directories = {root / directory for directory in sys.argv[1:]}
if not directories:
    raise SystemExit("no Rust packages selected")
if not directories.issubset(names):
    print("all")
    raise SystemExit(0)
selected = {names[directory] for directory in directories}
while True:
    consumers = {
        package["name"] for package in packages
        if any(names.get(Path(dep["path"])) in selected for dep in package["dependencies"] if dep.get("path"))
    }
    expanded = selected | consumers
    if expanded == selected:
        break
    selected = expanded
print(" ".join(sorted(selected)))
' "${crates[@]}"
}
