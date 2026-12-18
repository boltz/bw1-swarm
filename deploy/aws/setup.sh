#!/bin/bash
set -euxo pipefail

BUCKET="$1"
HOST="$2"
CHECKOUT="$3"
INPUTS="$4"

DATA=/var/lib/swarm
PORT=8787
SWAP_MB=2048
BINARY="$(dirname "$CHECKOUT")/target/release/swarm"

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y docker.io caddy git python3-venv

if ! swapon --show | grep -q /swapfile; then
	fallocate -l "${SWAP_MB}M" /swapfile
	chmod 600 /swapfile
	mkswap /swapfile
	swapon /swapfile
	echo "/swapfile none swap sw 0 0" >> /etc/fstab
fi

id swarm > /dev/null 2>&1 || useradd --system --create-home --home-dir "$DATA" --shell /usr/sbin/nologin swarm
usermod -aG docker swarm

aws s3 cp "s3://$BUCKET/bundle/files.tar.gz" - | tar -C / -xzf -
install -m 0755 "$BINARY" /usr/local/bin/swarm
chown -R swarm:swarm "$CHECKOUT" "$INPUTS"

changed="$(runuser -u swarm -- git -C "$CHECKOUT" status --porcelain)"
if [ -n "$changed" ]; then
	echo "the checkout has changed files after the copy" >&2
	exit 1
fi

mkdir -p /opt/swarm/verifier
aws s3 cp "s3://$BUCKET/bundle/Dockerfile" /opt/swarm/verifier/Dockerfile
docker build -t bw1-swarm-verifier /opt/swarm/verifier

python3 -m venv /opt/swarm/venv
/opt/swarm/venv/bin/pip install "clang-format>=22,<23"

install -d -o swarm -g swarm -m 0750 "$DATA" "$DATA/jobs"

cat > /etc/systemd/system/swarm.service << UNIT
[Unit]
Description=bw1-swarm coordinator and verifier
After=network-online.target docker.service
Wants=network-online.target
Requires=docker.service

[Service]
User=swarm
Group=swarm
SupplementaryGroups=docker
ExecStart=/usr/local/bin/swarm serve --data $DATA --bind 127.0.0.1:$PORT --verify-repo $CHECKOUT --mount $INPUTS --jobs $(nproc) --clang-format /opt/swarm/venv/bin/clang-format
Restart=on-failure
RestartSec=5
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
UNIT

cat > /etc/caddy/Caddyfile << CADDY
$HOST {
	request_body {
		max_size 4MB
	}
	reverse_proxy 127.0.0.1:$PORT
}
CADDY

cat > /etc/systemd/system/swarm-backup.service << UNIT
[Unit]
Description=Copy the bw1-swarm ledger and edits to the private bucket

[Service]
Type=oneshot
ExecStart=/snap/bin/aws s3 sync $DATA s3://$BUCKET/backup/ --only-show-errors
UNIT

cat > /etc/systemd/system/swarm-backup.timer << UNIT
[Unit]
Description=Hourly bw1-swarm backup

[Timer]
OnCalendar=hourly
Persistent=true

[Install]
WantedBy=timers.target
UNIT

systemctl daemon-reload
systemctl enable --now swarm.service swarm-backup.timer
systemctl enable caddy
systemctl restart caddy

for _ in $(seq 1 30); do
	if curl -fsS "http://127.0.0.1:$PORT/healthz"; then
		echo "setup finished"
		exit 0
	fi
	sleep 2
done
echo "the coordinator did not answer on port $PORT" >&2
exit 1
