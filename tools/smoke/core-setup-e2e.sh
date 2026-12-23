#!/bin/sh
# End-to-end test of "Set up core on server": run `zchat --setup-core`
# against a real SSH server and check that the core zchat uploaded runs
# there. Meant for a throwaway container with a zchat package installed (see
# packaging/README.md); the server is another throwaway container.
#
#   core-setup-e2e.sh HOST PORT USER KEYFILE
#
# KEYFILE is a private key the server accepts for USER. Environment:
#   ZCHAT       the zchat command (default: zchat)
#   CONFIG_DIR  where that zchat reads config.toml (default:
#               $XDG_CONFIG_HOME/zchat, with a fresh XDG_CONFIG_HOME)
# Prints "e2e: ok" (exit 0) or "e2e: FAIL …" (exit 1).
set -u

[ $# -eq 4 ] || { echo "usage: $0 HOST PORT USER KEYFILE" >&2; exit 2; }
host=$1 port=$2 user=$3 key=$4
zchat=${ZCHAT:-zchat}
fail() { echo "e2e: FAIL $*"; exit 1; }

work=$(mktemp -d)
if [ -z "${CONFIG_DIR:-}" ]; then
  export XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data"
  CONFIG_DIR=$XDG_CONFIG_HOME/zchat
fi
mkdir -p "$CONFIG_DIR" "$HOME/.ssh"
chmod 700 "$HOME/.ssh"
# In ~/.ssh, which a Flatpak'd zchat can read too.
id=$HOME/.ssh/zchat-e2e-key
cp "$key" "$id" && chmod 600 "$id"

# The host key, as if the user had accepted it in the assistant.
for _ in 1 2 3 4 5 6 7 8 9 10; do
  ssh-keyscan -p "$port" "$host" > "$work/kh" 2>/dev/null && [ -s "$work/kh" ] && break
  sleep 1
done
[ -s "$work/kh" ] || fail "no ssh server at $host:$port"
cat "$work/kh" >> "$HOME/.ssh/known_hosts"

cat > "$CONFIG_DIR/config.toml" <<EOF
[core]
enabled = false
host = "$host"
port = $port
user = "$user"
auth = "key"
identity_file = "$id"
# ssh finds ~ through the account database, not $HOME.
ssh_args = "-o UserKnownHostsFile=$HOME/.ssh/known_hosts"
setup_hint = false
EOF

out=$("$zchat" --setup-core </dev/null 2>&1)
echo "$out" | sed 's/^/  | /'
echo "$out" | grep -q "✓ done" || fail "zchat --setup-core did not finish"

ssh_srv() {
  ssh -p "$port" -i "$id" -o BatchMode=yes -o UserKnownHostsFile="$HOME/.ssh/known_hosts" "$user@$host" "$@"
}
remote=$(ssh_srv .local/bin/zchat-core version 2>&1) || fail "uploaded core does not run: $remote"
want=$("$zchat" --version | sed -n 's/^zchat \([0-9.]*\).*/\1/p')
echo "  server: $remote"
case $remote in
  "zchat-core $want "*) ;;
  *) fail "server runs '$remote', expected zchat-core $want" ;;
esac
ssh_srv .local/bin/zchat-core status >/dev/null 2>&1 || fail "core not running on the server"
echo "e2e: ok"
