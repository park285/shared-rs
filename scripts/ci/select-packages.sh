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
  local -a crates
  read -r -a crates <<< "$1"
  cargo metadata --offline --locked --no-deps --format-version 1 |
    jq -er -L scripts/ci --args 'include "affected-packages"; affected($ARGS.positional; true)' "${crates[@]}"
}
