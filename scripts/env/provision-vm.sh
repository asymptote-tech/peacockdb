#!/usr/bin/env bash
# Ready a VM for one developer, run on their own machine (llm-wiki/build-test.md, "A fresh VM").
#
#   provision-vm.sh <login>@<address> [--env <file>] [--user <name>] [--name <vm>] [--ref <branch>]
#                   [--gpu-key <file>] [--new-pat]
#   provision-vm.sh --new-pat
#
# <login> has sudo on the VM. The developer's Linux user there is --user, this machine's by default,
# and bootstrap-vm.sh runs as it at --ref on every run. --env is needed until ~/.config/peacock holds
# the storage keys. --gpu-key is a private key the GPU hosts already accept, beside its .pub,
# ~/.config/peacock/gpu_ed25519 by default. ~/.config/peacock/nebius.yaml must hold the two Nebius
# profiles nebius-profiles.sh cuts, and nothing else; a missing one is cut first, from
# ~/.nebius/config.yaml. The PAT, asked for once, the GPU key and nebius.yaml reach the VM on ssh's
# stdin alone. The VM is recorded as --name, its address by default. --new-pat replaces the PAT here
# and on every recorded VM it reaches. A rerun skips what is done. When ~/.config/peacock/authorized_keys
# exists, each key in it is a user on the VM named as its comment's <user>@<host>, with bash,
# passwordless sudo and that key; a key gone from the file stays on the VM.
[ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 4 ]; } || {
  echo "${0##*/}: this machine's bash is $BASH_VERSION, older than 4.4: install a current one (on macOS, brew install bash)" >&2; exit 2; }
# Above, in bash 3.2's syntax and before any source: macOS ships 3.2, and what follows needs 4.4.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
. "$here/../lib/peacock-config.sh"
# shellcheck source-path=SCRIPTDIR source=../lib/ssh-retry.sh
. "$here/../lib/ssh-retry.sh"
shopt -s inherit_errexit

die() { echo "provision-vm.sh: $*" >&2; exit 2; }

target="" env_in="" user="" name="" ref="" gpu_key="" new_pat=""
take() { [ -z "${!1}" ] || die "one $2 per call"; printf -v "$1" %s "$3"; }
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help) peacock_usage "${BASH_SOURCE[0]}" ;;
    --env|--user|--name|--ref|--gpu-key)
      [ -n "${2:-}" ] || die "$1 needs a value"
      case "$1" in
        --env) var=env_in ;; --user) var=user ;; --name) var=name ;; --ref) var=ref ;; --gpu-key) var=gpu_key ;;
      esac
      take "$var" "$1" "$2"
      shift 2 ;;
    --new-pat) take new_pat "$1" 1; shift ;;
    -*) die "unknown flag $1" ;;
    *) take target "<login>@<address>" "$1"; shift ;;
  esac
done
if [ -z "$target" ]; then
  [ -n "$new_pat" ] || die "name the VM: provision-vm.sh <login>@<address>, see --help"
  [ -z "$env_in$user$name$ref$gpu_key" ] || die "--env, --user, --name, --ref and --gpu-key ready a VM: name it, <login>@<address>"
else
  [[ "$target" =~ ^([a-z_][a-z0-9_-]*)@([^@[:space:]]+)$ ]] || die "not <login>@<address>: $target"
  login=${BASH_REMATCH[1]} address=${BASH_REMATCH[2]}
  user=${user:-$(id -un)}
  [[ "$user" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || die "not a Linux user name: $user"
  name=${name:-$address}
  [[ "$name" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || die "a VM's name is letters, digits, ., _ and -: $name"
  [ -z "$ref" ] || [[ "$ref" =~ ^[A-Za-z0-9][A-Za-z0-9._/-]*$ ]] || die "not a branch name: $ref"
  dev=$user@$address
fi

# What this machine must hold, checked before anything is written here or there. The one exception
# is a missing nebius.yaml: it is cut here, and kept when a later check refuses.
if [ -n "$target" ]; then
  for key in user.name user.email; do
    [ -n "$(git -C "$here" config --get "$key" || true)" ] \
      || die "this machine's git has no $key, which the VM's commits carry: git config --global $key <…>"
  done
  git_name=$(git -C "$here" config --get user.name)
  git_email=$(git -C "$here" config --get user.email)
  if [ -z "$env_in" ] && [ ! -f "$PEACOCK_ENV" ]; then
    die "no $PEACOCK_ENV yet: --env <file> names the storage keys you received"
  fi
  env_src=${env_in:-$PEACOCK_ENV}
  [ -f "$env_src" ] || die "no env file $env_src"
  peacock_env_is_storage_only "$env_src"
  peacock_env_has_storage "$env_src"
  gpu_key=${gpu_key:-$PEACOCK_GPU_KEY}
  [ -f "$gpu_key" ] || die "no GPU key $gpu_key: --gpu-key names a private key the GPU hosts accept"
  [ -f "$gpu_key.pub" ] || die "no $gpu_key.pub beside the GPU key: --gpu-key names a key with its .pub"
  peacock_nebius_cli
  peacock_nebius_config_cut
  peacock_nebius_config_checked "$PEACOCK_NEBIUS" "$PEACOCK_NEBIUS_CONFIG"
  # Each key as <name> <key line>, quoted for the remote shell: ssh joins its arguments with spaces.
  key_users=()
  if [ -f "$PEACOCK_AUTHORIZED_KEYS" ]; then
    n=0
    while IFS= read -r line || [ -n "$line" ]; do
      n=$((n + 1))
      [[ "$line" =~ ^[[:space:]]*(#|$) ]] && continue
      [[ "$line" =~ ^[[:space:]]*((ssh|ecdsa|sk)-[A-Za-z0-9@.-]+)[[:space:]]+([A-Za-z0-9+/]+=*)[[:space:]]+(([a-z_][a-z0-9_-]{0,31})@[^[:space:]]+)[[:space:]]*$ ]] \
        || die "$PEACOCK_AUTHORIZED_KEYS line $n: not <type> <key> <user>@<host>, the user the VM's account is named for"
      [ "${BASH_REMATCH[5]}" != root ] || die "$PEACOCK_AUTHORIZED_KEYS line $n: root is no developer's account"
      key_users+=("$(printf %q "${BASH_REMATCH[5]}")" \
        "$(printf %q "${BASH_REMATCH[1]} ${BASH_REMATCH[3]} ${BASH_REMATCH[4]}")")
    done < "$PEACOCK_AUTHORIZED_KEYS"
  fi
fi

# The token is read and checked before anything is kept, so a wrong one leaves nothing behind but a
# nebius.yaml cut above.
if [ -n "$new_pat" ] || [ ! -s "$PEACOCK_PAT" ]; then
  command -v gh > /dev/null || die "no gh on this machine to check the token with"
  origin=$(git -C "$here" remote get-url origin)
  [[ "$origin" =~ github\.com[:/]([^/]+)/([^/]+)$ ]] || die "the clone's origin is not a GitHub repository: $origin"
  owner=${BASH_REMATCH[1]} repo=${BASH_REMATCH[2]%.git}
  cat << EOF
A GitHub token for the VMs, made once and kept in $PEACOCK_PAT:
  https://github.com/settings/personal-access-tokens/new
  Resource owner: $owner. Repository access: only select repositories, $repo. An expiration.
  Repository permissions: Contents read and write, Pull requests read and write, Workflows read
  and write, Actions read and write, Commit statuses read-only, Metadata read-only.
Paste the token and press Enter; it is not shown:
EOF
  token=""
  IFS= read -rs token || true
  echo
  [ -n "$token" ] || die "no token given"
  [[ "$token" == github_pat_* ]] || die "not a fine-grained token (github_pat_…): make one as above"
  GH_TOKEN=$token gh api "repos/$owner/$repo" --silent > /dev/null 2>&1 \
    || die "the token cannot read $owner/$repo: check its resource owner, repository and Metadata permission"
fi

umask 077
install -d -m 700 "$PEACOCK_CONFIG"
chmod 700 "$PEACOCK_CONFIG"
if [ -n "${token:-}" ]; then
  printf '%s\n' "$token" > "$PEACOCK_PAT.new"
  mv "$PEACOCK_PAT.new" "$PEACOCK_PAT"
  unset token
fi

# One connection per <user>@<host>, opened at its first ssh and shared by the rest: a link that drops
# packets fails a new connection now and then, so a run makes as few as it can, and gives each of
# them six attempts over two and a half minutes of pauses.
SSH_RETRY_ATTEMPTS=6
SSH_RETRY_PAUSES="5 10 20 40 60"
ssh_opts=(-o StrictHostKeyChecking=accept-new -o ConnectTimeout=20)
masters=$(mktemp -d)
SSH_RETRY_CONTROL_PATH=$masters/%C
shared=()
stage=""
cleanup() {
  local who
  for who in "${shared[@]}"; do ssh_retry_unshare ssh "${ssh_opts[@]}" -- "$who"; done
  rm -rf "$masters" ${stage:+"$stage"}
}
trap cleanup EXIT
# share <who> — open <who>'s connection in this shell: one opened inside a pipeline is not recorded.
share() {
  [[ " ${shared[*]} " != *" $1 "* ]] || return 0
  ssh_retry_share ssh "${ssh_opts[@]}" -- "$1" || return
  shared+=("$1")
}
on() {
  local who=$1
  shift
  share "$who" || return
  ssh_retry ssh "${ssh_opts[@]}" -- "$who" "$@"
}
# remote_test <command> — <command>'s status as the developer on the VM; an ssh failure stops the run.
remote_test() {
  local rc=0
  on "$dev" "$1" < /dev/null || rc=$?
  [ "$rc" != 255 ] || die "cannot reach $dev over ssh"
  return "$rc"
}

if [ -n "$target" ]; then
  if [ -n "$env_in" ]; then peacock_env_normalised "$env_in" "$PEACOCK_ENV"; fi

  # The developer's own Linux user, reached with <login>'s keys. Its sudo widens nothing: the docker
  # group is root already. Joining the groups before its first login makes them its session's. Then
  # a user per key in authorized_keys, its key added to what its authorized_keys holds.
  on "$target" sudo bash -s -- "$user" "$login" "${key_users[@]}" << 'ROOT'
set -euo pipefail
user=$1 login=$2
shift 2
# From a file: uutils' install (Ubuntu 26.04) refuses /dev/stdin onto a file that exists.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
sudoer() {
  echo "$1 ALL=(ALL) NOPASSWD:ALL" > "$work/sudoers"
  install -m 440 "$work/sudoers" "/etc/sudoers.d/peacock-$1"
}
getent group docker > /dev/null || groupadd --system docker
getent group peacock > /dev/null || groupadd peacock
getent passwd "$user" > /dev/null || useradd --create-home --shell /bin/bash "$user"
usermod -aG docker,peacock "$user"
if [ "$user" != "$login" ]; then
  home=$(getent passwd "$user" | cut -d: -f6)
  gid=$(getent passwd "$user" | cut -d: -f4)
  if [ ! -s "$home/.ssh/authorized_keys" ]; then
    install -d -m 700 -o "$user" -g "$gid" "$home/.ssh"
    install -m 600 -o "$user" -g "$gid" "$(getent passwd "$login" | cut -d: -f6)/.ssh/authorized_keys" \
      "$home/.ssh/authorized_keys"
  fi
  sudoer "$user"
fi
while [ $# -gt 0 ]; do
  name=$1 key=$2
  shift 2
  getent passwd "$name" > /dev/null || useradd --create-home --shell /bin/bash "$name"
  usermod --shell /bin/bash "$name"
  home=$(getent passwd "$name" | cut -d: -f6)
  gid=$(getent passwd "$name" | cut -d: -f4)
  : > "$work/keys"
  if [ -f "$home/.ssh/authorized_keys" ]; then
    cat "$home/.ssh/authorized_keys" > "$work/keys"
    [ ! -s "$work/keys" ] || [ -z "$(tail -c 1 "$work/keys")" ] || echo >> "$work/keys"
  fi
  grep -qxF -- "$key" "$work/keys" || printf '%s\n' "$key" >> "$work/keys"
  install -d -m 700 -o "$name" -g "$gid" "$home/.ssh"
  install -m 600 -o "$name" -g "$gid" "$work/keys" "$home/.ssh/authorized_keys"
  [ "$name" = "$login" ] || sudoer "$name"
done
ROOT

  # Secrets on ssh's stdin only, from a copy named as the VM keeps them. They go before bootstrap,
  # which fetches clickbench.sf1 with peacock.env's keys. nebius.yaml is copied, never read: only
  # the CLI reads it.
  # Staged in ~/.config/peacock, as every secret stays: a killed run leaves nothing in /tmp.
  share "$dev"
  stage=$(mktemp -d "$PEACOCK_CONFIG/provision.XXXXXX")
  cp "$PEACOCK_ENV" "$stage/peacock.env"
  cp "$gpu_key" "$stage/gpu_ed25519"
  cp "$gpu_key.pub" "$stage/gpu_ed25519.pub"
  cp "$PEACOCK_NEBIUS_CONFIG" "$stage/nebius.yaml"
  chmod 600 "$stage"/*
  tar -C "$stage" -cf - peacock.env gpu_ed25519 gpu_ed25519.pub nebius.yaml \
    | on "$dev" 'umask 077 && mkdir -p .config/peacock && chmod 700 .config/peacock && tar -C .config/peacock -xf -'
  rm -rf "$stage"

  # Every run: bootstrap-vm.sh skips what is done, and refuses a --ref the clone is not on.
  run='f=$(mktemp) && cat > "$f" && bash "$f"'
  if [ -n "$ref" ]; then run+=" --ref $(printf %q "$ref")"; fi
  on "$dev" "$run"'; s=$?; rm -f "$f"; exit $s' < "$here/bootstrap-vm.sh"

  if [ -n "$new_pat" ] || ! remote_test 'env -u GH_TOKEN -u GITHUB_TOKEN gh auth status > /dev/null 2>&1'; then
    on "$dev" 'gh auth login --with-token --insecure-storage' < "$PEACOCK_PAT"
  fi
  on "$dev" 'gh auth setup-git' < /dev/null
  printf '%s\n%s\n' "$git_name" "$git_email" \
    | on "$dev" 'IFS= read -r n && IFS= read -r e && git config --global user.name "$n" && git config --global user.email "$e"'

  vms=$(mktemp "$PEACOCK_VMS.XXXXXX")
  if [ -f "$PEACOCK_VMS" ]; then awk -v n="$name" '$1 != n' "$PEACOCK_VMS" > "$vms"; fi
  echo "$name $dev" >> "$vms"
  mv "$vms" "$PEACOCK_VMS"
fi

# Every other recorded VM: one that is down keeps the old token and is named, and the rest go on.
failed=""
if [ -n "$new_pat" ] && [ -s "$PEACOCK_VMS" ]; then
  while read -r -u 3 vm_name vm_target; do
    [ "$vm_name" != "$name" ] || continue
    rc=0
    on "$vm_target" 'gh auth login --with-token --insecure-storage' < "$PEACOCK_PAT" || rc=$?
    case "$rc" in
      0) echo "the new PAT is on $vm_name ($vm_target)" ;;
      255) echo "cannot reach $vm_name ($vm_target): it keeps the old PAT until provision-vm.sh --new-pat reaches it" >&2 ;;
      *) echo "provision-vm.sh: gh on $vm_name ($vm_target) refused the new PAT" >&2; failed=1 ;;
    esac
  done 3< "$PEACOCK_VMS"
fi

# Claude's login is finished by a person, so it needs this terminal; without one it is named instead.
# The path is spelled out: ssh's PATH on the VM has no ~/.local/bin.
if [ -n "$target" ]; then
  login_cmd='DISABLE_AUTOUPDATER=1 ~/.local/bin/claude auth login'
  if remote_test 'test -s "$HOME/.claude/.credentials.json"'; then
    echo "Claude Code is logged in on $dev"
  elif [ -t 0 ]; then
    ssh_retry ssh "${ssh_opts[@]}" -t -- "$dev" "$login_cmd"
  else
    echo "Claude Code is not logged in on $dev: run ssh -t $dev '$login_cmd'" >&2
  fi
fi
[ -z "$failed" ] || exit 1
