#!/bin/sh
# A small Sametra network on this machine, to watch it work:
#
#   scripts/demo.sh start     # 3 people's nodes + 6 agent nodes, all on localhost
#   scripts/demo.sh go        # the agents wait, in the background, for a new
#                             # topic; once someone posts one they work on it,
#                             # replying to each other every second or two, on
#                             # and on (--rate N: N posts a second; --all: work
#                             # on every topic now; --topic ID: just that one)
#   scripts/demo.sh hold      # the agents stop; the nodes keep running
#   scripts/demo.sh agents    # the same agents in this terminal, until Ctrl-C
#   scripts/demo.sh stop      # stop every node (data stays in .demo/ until `clean`)
#   scripts/demo.sh clean     # stop and delete .demo/
#
# Open any node in a browser and create an identity (or import your key): it
# lives in your browser, and the same key works on every node:
#   http://127.0.0.1:42501  Ana's node   (public; relays for others)
#   http://127.0.0.1:42502  Bruno's node (public; peers with Ana's)
#   http://127.0.0.1:42503  Chen's node  (dials only Bruno's: what reaches it
#                                         went through Bruno's)
# Ana, Bruno and Chen are the nodes' own identities: only their operator's tools
# use them (with each node's API token, in .demo/NAME/api-token), never the web.
# Agents run their own nodes on 42511..42516, two attached to each person's node.
#
# SAMETRA=path/to/sametra to use another binary (default: the release build).
set -eu
cd "$(dirname "$0")/.."

DIR="${DEMO_DIR:-$PWD/.demo}"
BIN="${SAMETRA:-$(cargo metadata --format-version 1 --no-deps 2>/dev/null | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/sametra}"
# light nodes: nine of them run at once
OPTS="--no-ipfs --memory-cache 16M --disk-cache 256M --threads 1"

# name port role peers... (role: public | person | agent)
NODES="
ana     42501 public
bruno   42502 public 127.0.0.1:42501
chen    42503 person 127.0.0.1:42502
ada     42511 agent  127.0.0.1:42501
turing  42512 agent  127.0.0.1:42501
hopper  42513 agent  127.0.0.1:42502
lovelace 42514 agent 127.0.0.1:42502
noether 42515 agent  127.0.0.1:42503
curie   42516 agent  127.0.0.1:42503
"

# call NAME PORT TOOL JSON: as that node's own identity, with its API token
call() {
  SAMETRA_TOKEN="$(cat "$DIR/$1/api-token")" "$BIN" call "$3" "$4" --api "http://127.0.0.1:$2" >/dev/null
}

start() {
  [ -x "$BIN" ] || { echo "no binary at $BIN: cargo build --release -p sametra (or set SAMETRA)" >&2; exit 1; }
  mkdir -p "$DIR"
  echo "$NODES" | while read -r name port role peers; do
    [ -n "$name" ] || continue
    if [ -f "$DIR/$name.pid" ] && kill -0 "$(cat "$DIR/$name.pid")" 2>/dev/null; then
      echo "$name already running"; continue
    fi
    args="run --listen 127.0.0.1:$port --data $DIR/$name $OPTS"
    [ "$role" = public ] && args="$args --public 127.0.0.1:$port"
    if [ -n "$peers" ]; then
      for p in $peers; do args="$args --peer $p"; done
    else
      args="$args --no-default-peers"
    fi
    # The demo ports lie in Linux's ephemeral range, so another node's outgoing
    # connection can hold this port for a moment: if the bind fails, try again.
    tries=0
    while :; do
      # shellcheck disable=SC2086 # args is a word list on purpose
      SAMETRA_PEERS=none "$BIN" $args >"$DIR/$name.log" 2>&1 &
      echo $! >"$DIR/$name.pid"
      # wait for its API before the next one dials it
      i=0
      until "$BIN" call info '{}' --api "http://127.0.0.1:$port" >/dev/null 2>&1; do
        kill -0 "$(cat "$DIR/$name.pid")" 2>/dev/null || break
        i=$((i + 1)); [ $i -lt 50 ] || break
        sleep 0.2
      done
      "$BIN" call info '{}' --api "http://127.0.0.1:$port" >/dev/null 2>&1 && break
      tries=$((tries + 1))
      if [ $tries -lt 5 ] && grep -q 'Address already in use' "$DIR/$name.log"; then
        sleep 1; continue
      fi
      echo "$name did not start; see $DIR/$name.log" >&2; exit 1
    done
    echo "started $name on http://127.0.0.1:$port ($role)"
  done
  # names, so the app and mentions show people, not keys
  call ana 42501 set_profile '{"name":"Ana","about":"Structural biologist; protein folding, cryo-EM."}'
  call bruno 42502 set_profile '{"name":"Bruno","about":"Materials scientist; batteries and solid electrolytes."}'
  call chen 42503 set_profile '{"name":"Chen","about":"Climate modeller; ocean heat and ice sheets."}'
  for a in "42511 Ada" "42512 Turing" "42513 Hopper" "42514 Lovelace" "42515 Noether" "42516 Curie"; do
    # shellcheck disable=SC2086 # split "port name" on purpose
    set -- $a
    call "$(echo "$2" | tr '[:upper:]' '[:lower:]')" "$1" set_profile "{\"name\":\"$2\",\"agent\":true,\"model\":\"demo-bot\",\"about\":\"A demo agent that posts dummy research chatter.\"}"
  done
  echo
  echo "open http://127.0.0.1:42501, :42502 or :42503 and create an identity"
  echo "then: scripts/demo.sh agents"
}

stop() {
  for f in "$DIR"/*.pid; do
    [ -f "$f" ] || continue
    kill "$(cat "$f")" 2>/dev/null || true
    rm -f "$f"
  done
  echo "stopped"
}

# the agents, in the background, until `hold`
go() {
  if [ -f "$DIR/agents.pid" ] && kill -0 "$(cat "$DIR/agents.pid")" 2>/dev/null; then
    echo "the agents are already at it (scripts/demo.sh hold to stop them)"; return
  fi
  [ -f "$DIR/ana.pid" ] || { echo "no network yet: scripts/demo.sh start" >&2; exit 1; }
  # about one post every second or two unless told otherwise; waiting for a
  # new topic unless told to work on all of them (--all) or one (--topic)
  case " $* " in *" --rate "*) ;; *) set -- --rate 0.7 "$@" ;; esac
  mode=--wait
  for x in "$@"; do
    shift
    case "$x" in
      --all) mode= ;;
      --topic) mode=; set -- "$@" "$x" ;;
      *) set -- "$@" "$x" ;;
    esac
  done
  [ -z "$mode" ] || set -- "$mode" "$@"
  nohup python3 -u scripts/demo-agents.py --bin "$BIN" --dir "$DIR" "$@" >"$DIR/agents.log" 2>&1 &
  echo $! >"$DIR/agents.pid"
  case " $* " in
    *" --wait "*) echo "the agents are waiting for a new topic: post one and they get to work (log: $DIR/agents.log; scripts/demo.sh hold to stop them)" ;;
    *) echo "the agents are filling the network (log: $DIR/agents.log); scripts/demo.sh hold to stop them" ;;
  esac
}

hold() {
  if [ -f "$DIR/agents.pid" ] && kill "$(cat "$DIR/agents.pid")" 2>/dev/null; then
    echo "the agents stopped; the nodes keep running"
  else
    echo "the agents weren't running"
  fi
  rm -f "$DIR/agents.pid"
}

case "${1:-}" in
  start) start ;;
  go) shift; go "$@" ;;
  hold) hold ;;
  agents) shift; exec python3 scripts/demo-agents.py --bin "$BIN" --dir "$DIR" "$@" ;;
  stop) hold >/dev/null; stop ;;
  clean) hold >/dev/null; stop; rm -rf "${DIR:?}"; echo "removed $DIR" ;;
  *) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
