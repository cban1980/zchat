#!/bin/sh
# A throwaway SSH server for the setup-core e2e test: user srv, key /e2e/key.pub.
set -e
if command -v apk >/dev/null; then
  apk add -q openssh-server
  adduser -D srv
else
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq && apt-get install -y -qq openssh-server >/dev/null
  useradd -m -s /bin/sh srv
fi
# Not locked (sshd refuses locked accounts), but no password either.
usermod -p '*' srv 2>/dev/null || sed -i 's/^srv:!:/srv:*:/' /etc/shadow
mkdir -p /home/srv/.ssh && cp /e2e/key.pub /home/srv/.ssh/authorized_keys
chown -R srv /home/srv/.ssh && chmod 700 /home/srv/.ssh && chmod 600 /home/srv/.ssh/authorized_keys
ssh-keygen -A >/dev/null && mkdir -p /run/sshd
exec /usr/sbin/sshd -D -e
