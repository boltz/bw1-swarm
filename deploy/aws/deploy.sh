#!/usr/bin/env bash
set -euo pipefail
export MSYS_NO_PATHCONV=1

cd "$(dirname "$0")"

if [ ! -f deploy.env ]; then
	echo "copy deploy.env.example to deploy.env and fill it in" >&2
	exit 1
fi
set -a
. ./deploy.env
set +a

: "${SWARM_AWS_PROFILE:?}" "${SWARM_AWS_REGION:?}" "${SWARM_HOST:?}" "${SWARM_ZONE_ID:?}"
: "${SWARM_VPC_ID:?}" "${SWARM_SUBNET_ID:?}" "${SWARM_CHECKOUT:?}" "${SWARM_INPUTS:?}"

FILES_STACK=bw1-swarm-files
SERVER_STACK=bw1-swarm-server
DATA=/var/lib/swarm
BUNDLE_BYTES=2000000000
PYTHON="$(command -v python3 || command -v python)"

cloud() {
	aws --profile "$SWARM_AWS_PROFILE" --region "$SWARM_AWS_REGION" --no-cli-pager "$@"
}

bucket() {
	echo "bw1-swarm-files-$(cloud sts get-caller-identity --query Account --output text)"
}

instance() {
	cloud cloudformation describe-stacks --stack-name "$SERVER_STACK" \
		--query "Stacks[0].Outputs[?OutputKey=='InstanceId'].OutputValue" --output text
}

server_parameters() {
	echo "HostName=$SWARM_HOST" "HostedZoneId=$SWARM_ZONE_ID" "Bucket=$(bucket)" \
		"VpcId=$SWARM_VPC_ID" "SubnetId=$SWARM_SUBNET_ID" \
		"AllowedCidr=${SWARM_ALLOWED_CIDR:-0.0.0.0/0}" "InstanceType=${SWARM_INSTANCE_TYPE:-t3.small}" \
		"Checkout=$SWARM_CHECKOUT" "Inputs=$SWARM_INPUTS"
}

on_server() {
	local id command_id status
	id="$(instance)"
	command_id="$(cloud ssm send-command --instance-ids "$id" --document-name AWS-RunShellScript \
		--parameters "$("$PYTHON" -c 'import json, sys; print(json.dumps({"commands": [sys.argv[1]]}))' "$1")" \
		--query Command.CommandId --output text)"
	while :; do
		sleep 2
		status="$(cloud ssm get-command-invocation --command-id "$command_id" --instance-id "$id" \
			--query Status --output text 2> /dev/null || echo Pending)"
		case "$status" in Pending | InProgress | Delayed) ;; *) break ;; esac
	done
	cloud ssm get-command-invocation --command-id "$command_id" --instance-id "$id" \
		--query "[StandardOutputContent, StandardErrorContent]" --output text
	[ "$status" = Success ]
}

case "${1:-}" in
check)
	cloud cloudformation validate-template --template-body file://files.yaml --query Description --output text
	cloud cloudformation validate-template --template-body file://server.yaml --query Description --output text
	;;
files)
	cloud cloudformation deploy --stack-name "$FILES_STACK" --template-file files.yaml \
		--parameter-overrides "BucketName=$(bucket)"
	;;
bundle)
	target="s3://$(bucket)/bundle"
	paths="${SWARM_CHECKOUT#/} ${SWARM_INPUTS#/} $(dirname "${SWARM_CHECKOUT#/}")/target/release/swarm"
	pack="tar -C / -cf - --exclude=build/probe-sweep --exclude=build/codegen-check $paths | gzip -1"
	cloud s3 cp setup.sh "$target/setup.sh"
	cloud s3 cp ../../verifier/Dockerfile "$target/Dockerfile"
	# shellcheck disable=SC2086
	$SWARM_BUILD_SSH "${SWARM_BUILD_SHELL:-} bash -c \"$pack\"" |
		cloud s3 cp - "$target/files.tar.gz" --expected-size "$BUNDLE_BYTES"
	cloud s3 ls "$target/"
	cloud s3 cp "$target/files.tar.gz" - | gzip -t
	;;
binary)
	target="s3://$(bucket)/bundle/swarm"
	built="$(dirname "$SWARM_CHECKOUT")/target/release/swarm"
	# shellcheck disable=SC2086
	$SWARM_BUILD_SSH "${SWARM_BUILD_SHELL:-} bash -c \"cat $built\"" | cloud s3 cp - "$target"
	on_server "aws s3 cp $target /tmp/swarm.new && chmod 0755 /tmp/swarm.new && /tmp/swarm.new --help > /dev/null && cp -p /usr/local/bin/swarm /usr/local/bin/swarm.previous && install -m 0755 /tmp/swarm.new /usr/local/bin/swarm && rm /tmp/swarm.new && systemctl restart swarm && sleep 3 && curl -fsS http://127.0.0.1:8787/healthz"
	;;
plan)
	# shellcheck disable=SC2046
	cloud cloudformation deploy --stack-name "$SERVER_STACK" --template-file server.yaml \
		--capabilities CAPABILITY_IAM --no-execute-changeset --parameter-overrides $(server_parameters)
	;;
up)
	# shellcheck disable=SC2046
	cloud cloudformation deploy --stack-name "$SERVER_STACK" --template-file server.yaml \
		--capabilities CAPABILITY_IAM --parameter-overrides $(server_parameters)
	cloud cloudformation describe-stacks --stack-name "$SERVER_STACK" \
		--query "Stacks[0].Outputs[].[OutputKey, OutputValue]" --output text
	;;
status)
	on_server "systemctl is-active swarm caddy docker; tail -n 5 /var/log/swarm-setup.log; curl -fsS http://127.0.0.1:8787/healthz"
	curl -fsS "https://$SWARM_HOST/healthz"
	;;
job)
	shift
	for file in "$@"; do
		name="$(basename "$file")"
		cloud s3 cp "$file" "s3://$(bucket)/jobs/$name"
		on_server "aws s3 cp s3://$(bucket)/jobs/$name $DATA/jobs/$name && chown swarm:swarm $DATA/jobs/$name && runuser -u swarm -- swarm job-check $DATA/jobs/$name"
	done
	;;
job-for-unit)
	shift
	on_server "runuser -u swarm -- swarm job-for-unit --repo $SWARM_CHECKOUT --out $DATA/jobs $*"
	;;
set-job)
	shift
	on_server "runuser -u swarm -- swarm set-job --data $DATA $*"
	;;
overview)
	on_server "runuser -u swarm -- swarm overview --data $DATA"
	;;
token | revoke)
	command="$1"
	shift
	on_server "runuser -u swarm -- swarm $command --data $DATA $*"
	;;
board)
	shift
	on_server "runuser -u swarm -- swarm board --ledger $DATA/ledger.jsonl $*"
	;;
log)
	on_server "journalctl -u swarm -n ${2:-40} --no-pager"
	;;
stop)
	cloud ec2 stop-instances --instance-ids "$(instance)" --query "StoppingInstances[0].CurrentState.Name" --output text
	;;
start)
	cloud ec2 start-instances --instance-ids "$(instance)" --query "StartingInstances[0].CurrentState.Name" --output text
	;;
down)
	on_server "systemctl start swarm-backup.service" || echo "no last backup was taken" >&2
	cloud cloudformation delete-stack --stack-name "$SERVER_STACK"
	cloud cloudformation wait stack-delete-complete --stack-name "$SERVER_STACK"
	;;
*)
	echo "usage: deploy.sh check | files | bundle | binary | plan | up | status | job FILE... | job-for-unit ARGS | set-job ARGS | overview | token ARGS | revoke ARGS | board ARGS | log [LINES] | stop | start | down" >&2
	exit 2
	;;
esac
