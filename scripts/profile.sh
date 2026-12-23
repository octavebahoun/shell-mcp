#!/bin/sh
# Profilage reproductible : service + adaptateurs + Bash + commandes, 1 puis 5 sessions.
# Usage : scripts/profile.sh   (build release requis : cargo build --release --offline)
set -eu
BIN="${1:-./target/release/shell-mcp}"
[ -x "$BIN" ] || { echo "binaire release absent : cargo build --release --offline" >&2; exit 1; }
PY=$(command -v python3)

run_case() {
  sessions="$1"; active="$2"
  dir=$(mktemp -d)
  export SHELL_MCP_RUNTIME_DIR="$dir"
  "$BIN" serve >/dev/null 2>&1 &
  svc=$!
  pids=""
  for i in $(seq 1 "$sessions"); do
    SHELL_MCP_AGENT_ID="bench-$i" "$PY" - "$BIN" "$active" << 'PYEOF' &
import json, subprocess, sys, time, statistics
bin, active = sys.argv[1], sys.argv[2]
p = subprocess.Popen([bin, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                     env={**__import__("os").environ})
def req(method, params, id):
    p.stdin.write(json.dumps({"jsonrpc":"2.0","id":id,"method":method,"params":params})+"\n"); p.stdin.flush()
    return json.loads(p.stdout.readline())
req("initialize", {"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"bench","version":"0"}}, 1)
r = req("tools/call", {"name":"shell_open","arguments":{"cwd":"/tmp"}}, 2)
sid = r["result"]["structuredContent"]["session_id"]
lat = []
for i in range(30):
    t0 = time.perf_counter()
    if active == "1":
        req("tools/call", {"name":"shell_execute","arguments":{"id":sid,"command":"echo bench; seq 1 50","wait_ms":3000}}, 10+i)
    else:
        req("tools/call", {"name":"shell_status","arguments":{"id":sid}}, 10+i)
    lat.append((time.perf_counter()-t0)*1000)
lat.sort()
print(f"latences ms p50={lat[len(lat)//2]:.2f} p95={lat[int(len(lat)*0.95)]:.2f}")
time.sleep(3)
req("tools/call", {"name":"shell_close","arguments":{"id":sid}}, 99)
p.terminate()
PYEOF
    pids="$pids $!"
  done
  sleep 1
  echo "--- processus (service=$svc) : PID PPID RSS_Ko %CPU COMM ---"
  ps -o pid,ppid,rss,%cpu,comm -p "$svc" || true
  for kid in $(pgrep -P "$svc" || true); do ps -o pid,ppid,rss,%cpu,comm -p "$kid" || true; done
  for pid in $pids; do wait "$pid"; done
  kill "$svc" 2>/dev/null || true
  wait "$svc" 2>/dev/null || true
  rm -rf "$dir"
}

echo "== 1 session au repos =="; run_case 1 0
echo "== 1 session en activité =="; run_case 1 1
echo "== 5 sessions au repos =="; run_case 5 0
echo "== 5 sessions en activité =="; run_case 5 1
