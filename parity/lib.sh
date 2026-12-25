# Functions which start servers and copy data. Sourced by parity/run, e2e/run, and bench/run, which first set:
#   here   the directory of this file        db    sqlite or postgres
#   keep   not empty to keep the servers     pg    version of PostgreSQL
. "$here/../upstream.env"
original=$KOMGA_IMAGE
ours=komga-rs-release:$(docker version -f '{{.Server.Arch}}') # made by ./dev release-image
prefix=komga-rs-parity
tools=komga-rs-parity
network=komga-rs
memory=1000m
java_options="-XX:MaxRAMPercentage=45 -XX:TieredStopAtLevel=1" # starts faster, only read by the original
server_options=() # more options of docker run

run=$prefix-$$
snap=$prefix-snap-$db
library=$prefix-small
label=(--label komga-rs --label "komga-rs-parity-run=$$")

cleanup() {
  [ -z "$keep" ] || { echo "kept: containers and volumes $run-*"; return; }
  docker ps -aq --filter "label=komga-rs-parity-run=$$" | xargs docker rm -fv >/dev/null 2>&1 || true
  docker volume ls -q --filter "label=komga-rs-parity-run=$$" | xargs docker volume rm >/dev/null 2>&1 || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM

ensure() {
  docker network inspect $network >/dev/null 2>&1 || docker network create --label komga-rs $network >/dev/null
  docker build -q --label komga-rs -t $tools "$here" >/dev/null
  mkdir -p "$here/out"
  # without space, servers fail in ways which look like differences
  local free; free=$(docker run --rm "${label[@]}" $tools df -Pm / | awk 'NR == 2 { print $4 }')
  [ "$free" -ge 700 ] || { echo "only $free MB free on the disk of Docker, 700 MB are needed" >&2; exit 2; }
}
volume() { docker volume inspect "$1" >/dev/null 2>&1 || docker volume create --label komga-rs "$1" >/dev/null; }
work_volume() { docker volume create "${label[@]}" "$1" >/dev/null; }

# python in the tools container; extra docker options in $mounts
mounts=()
since=
tool() {
  docker run --rm -i "${label[@]}" --network $network --memory 1g -v "$here:/parity:ro" -v "$here/out:/out" \
    -v "$here/../tests/fixtures:/fixtures:ro" -v "$here/../crates/server/assets/openapi.json:/openapi.json:ro" \
    -e PARITY_DB="$db" -e PARITY_SINCE="$since" -e PARITY_PG="$run-pg" ${mounts[@]+"${mounts[@]}"} $tools python -m "$@"
}

start_pg() {
  [ "$db" = postgres ] || return 0
  docker run -d --name "$run-pg" "${label[@]}" --network $network --memory 512m --tmpfs /pgdata -e PGDATA=/pgdata/data \
    -e POSTGRES_USER=komga -e POSTGRES_PASSWORD=komga -e POSTGRES_DB=left postgres:"$pg" -c fsync=off -c max_locks_per_transaction=256 >/dev/null
  until docker exec "$run-pg" pg_isready -q -h 127.0.0.1 -U komga -d left; do sleep 0.3; done
  docker exec "$run-pg" createdb -U komga right
}

# start_server left|right IMAGE COMMAND LIBRARY_MOUNT
# Dates of files are stored in the timezone of the server, so it must not be UTC.
start_server() {
  local side=$1 image=$2 command=$3 books=$4 env=()
  if [ "$image" = "$ours" ] && ! docker image inspect "$image" >/dev/null 2>&1; then
    echo "there is no image $image, make it with ./dev release-image" >&2; exit 2
  fi
  if [ "$db" = postgres ]; then
    env=(-e "KOMGA_POSTGRESQL_URL=jdbc:postgresql://$run-pg:5432/$side" -e KOMGA_POSTGRESQL_USERNAME=komga -e KOMGA_POSTGRESQL_PASSWORD=komga)
  fi
  # shellcheck disable=SC2086
  docker run -d --name "$run-$side" --hostname server "${label[@]}" --network $network --memory $memory -e TZ=America/New_York \
    -e JAVA_TOOL_OPTIONS="$java_options" ${server_options[@]+"${server_options[@]}"} ${env[@]+"${env[@]}"} \
    -v "$run-$side:/config" --mount "$books" "$image" $command >/dev/null
}
stop_server() { docker stop -t 30 "$run-$1" >/dev/null; docker rm "$run-$1" >/dev/null; }

readonly_books="type=volume,src=$library,dst=/books,volume-subpath=books,readonly"

make_library() { # kind, volume
  volume "$2"
  mounts=(-v "$2:/library"); tool tool.library "$1" /library; mounts=()
}

# The data all comparisons start from, always made by the original server.
make_snapshot() {
  make_library small $library
  volume "$snap"
  local version
  version=$(cd "$here" && cat tool/library.py tool/setup.py tool/client.py | cksum | cut -d' ' -f1)-$original-$([ "$db" = sqlite ] || echo "$pg")
  mounts=(-v "$snap:/snap")
  [ "$(docker run --rm "${label[@]}" -v "$snap:/snap:ro" $tools sh -c 'cat /snap/version 2>/dev/null || true')" != "$version" ] || { mounts=(); return 0; }
  echo "preparing data ($db)"
  docker run --rm "${label[@]}" -v "$snap:/snap" $tools sh -c 'rm -rf /snap/* && mkdir /snap/config'
  start_pg
  work_volume "$run-left"
  mounts=(-v "$run-left:/left" -v "$library:/library:ro" -v "$snap:/snap")
  tool tool.setup fonts /left
  start_server left $original '' "$readonly_books"
  tool tool.setup data "$run-left" || { docker logs --tail 8 "$run-left"; exit 1; }
  stop_server left
  # with the tools of the server, which have the right version
  [ "$db" = sqlite ] || docker exec "$run-pg" pg_dump -U komga -Fc left | docker run --rm -i "${label[@]}" -v "$snap:/snap" $tools sh -c 'cat > /snap/dump'
  docker run --rm "${label[@]}" -v "$run-left:/left" -v "$snap:/snap" $tools sh -c "
    set -e; rm -rf /left/logs; cp -a /left/. /snap/config/
    echo '$version' > /snap/version"
  [ "$db" = sqlite ] || docker rm -fv "$run-pg" >/dev/null
  docker volume rm "$run-left" >/dev/null
  mounts=()
}

# One copy of the snapshot for each of the servers
restore() { # left, right
  start_pg
  local side
  for side in "$@"; do
    work_volume "$run-$side"
    docker run --rm "${label[@]}" -v "$run-$side:/config" -v "$snap:/snap:ro" $tools cp -a /snap/config/. /config/
  done
  [ "$db" = postgres ] || return 0
  for side in "$@"; do
    docker run --rm "${label[@]}" -v "$snap:/snap:ro" $tools cat /snap/dump | docker exec -i "$run-pg" pg_restore -U komga --exit-on-error -d $side
  done
}

# Each server gets its own files. Hard links keep the creation dates, which are used by the servers.
writable_books() {
  work_volume "$run-none"
  docker run --rm "${label[@]}" -v "$library:/library" $tools sh -c "
    mkdir -p /library/runs && find /library/runs -mindepth 1 -maxdepth 1 -mmin +120 -exec rm -rf {} +
    # the copy has the date of the original, and others would remove it as too old
    for s in left right; do cp -al /library/books /library/runs/$run-\$s && touch /library/runs/$run-\$s; done"
}
drop_books() { docker run --rm "${label[@]}" -v "$library:/library" $tools sh -c "rm -rf /library/runs/$run-*"; }
books_of() { echo "type=volume,src=$library,dst=/books,volume-subpath=runs/$run-$1"; }
