#!/usr/bin/env bash
# Benchmarks Pixtimize against other self-hosted image servers. See bench/README.md.
set -euo pipefail
cd "$(dirname "$0")"

TARGETS=${TARGETS:-"pixtimize imgproxy imagor thumbor imaginary"}
SCENARIOS=${SCENARIOS:-"cold warm"}
DURATION=${DURATION:-30s}
VUS_COLD=${VUS_COLD:-8}
VUS_WARM=${VUS_WARM:-32}

# Plain functions instead of associative arrays: macOS ships bash 3.2.
base_url() {
  case $1 in
    pixtimize) echo http://pixtimize:3000 ;;
    imgproxy) echo http://imgproxy:8080 ;;
    imagor) echo http://imagor:8000 ;;
    thumbor) echo http://thumbor:8888 ;;
    imaginary) echo http://imaginary:9000 ;;
  esac
}
host_port() {
  case $1 in
    pixtimize) echo 8081 ;;
    imgproxy) echo 8082 ;;
    imaginary) echo 8083 ;;
    imagor) echo 8084 ;;
    thumbor) echo 8085 ;;
  esac
}

for t in $TARGETS; do
  [[ -n $(base_url "$t") ]] || { echo "Unknown target: $t (known: pixtimize imgproxy imagor thumbor imaginary)" >&2; exit 1; }
done

shopt -s nullglob
images=()
for f in images/*.{jpg,jpeg,png,webp}; do images+=("$(basename "$f")"); done
if (( ${#images[@]} == 0 )); then
  echo "No images in bench/images. Run ./scripts/fetch-images.sh or copy your own." >&2
  exit 1
fi

# Recreate everything (including anonymous volumes) so no cache survives from
# a previous run: every "cold" request is then a real render.
echo "==> Starting fresh stack: $TARGETS"
docker compose up -d --build --force-recreate --renew-anon-volumes s3 redis $TARGETS
docker compose run --rm init >/dev/null

for t in $TARGETS; do
  printf "==> Waiting for %s" "$t"
  until [[ $(curl -s -o /dev/null -w '%{http_code}' "http://localhost:$(host_port "$t")/") != 000 ]]; do
    printf .; sleep 1
  done
  echo
done

# If a server died during a run, show why and restart it for the next run.
check_alive() {
  [[ -n $(docker compose ps -q --status running "$1") ]] && return
  local id; id=$(docker compose ps -aq "$1")
  echo "!! $1 stopped during the run: $(docker inspect -f 'exit code {{.State.ExitCode}}, OOM killed: {{.State.OOMKilled}}' "$id")" >&2
  docker compose logs --no-log-prefix --tail 30 "$1" >&2
  echo "!! restarting $1" >&2
  docker compose up -d "$1" >/dev/null
  until [[ $(curl -s -o /dev/null -w '%{http_code}' "http://localhost:$(host_port "$1")/") != 000 ]]; do sleep 1; done
}

# Samples a container's memory until killed, one reading per line.
sample_memory() {
  while docker stats --no-stream --format '{{.MemUsage}}' "$1" 2>/dev/null; do :; done
}

mkdir -p results
rm -f results/*.json results/*.mem
for scenario in $SCENARIOS; do
  vus=$VUS_COLD; [[ $scenario == warm ]] && vus=$VUS_WARM
  for image in "${images[@]}"; do
    for t in $TARGETS; do
      result=results/$t-$scenario-$image
      sample_memory "$(docker compose ps -q "$t")" > "$result.mem" &
      sampler=$!
      out=$(docker compose run --rm -T \
        -e TARGET="$t" -e BASE_URL="$(base_url "$t")" -e IMAGE="$image" -e SCENARIO="$scenario" \
        -e VUS="$vus" -e DURATION="$DURATION" \
        k6 run --quiet /scripts/bench.js 2>&1 || true)
      kill "$sampler" 2>/dev/null || true
      wait "$sampler" 2>/dev/null || true
      # Errors are counted in the report, so drop k6's per-request warnings.
      printf '%s\n' "$out" | grep -v -e 'msg="Request Failed"' -e '^RESULT_JSON ' || true
      json=$(printf '%s\n' "$out" | sed -n 's/^RESULT_JSON //p')
      [[ -n $json ]] && printf '%s\n' "$json" > "$result.json"
      check_alive "$t"
    done
  done
done

python3 scripts/report.py results > results/report.md
echo
cat results/report.md
echo
echo "Report saved to bench/results/report.md. Stop the stack with: docker compose down -v"
