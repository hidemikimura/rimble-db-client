#!/bin/sh
# Starts throwaway MySQL / MariaDB / PostgreSQL containers for integration tests
# and manual testing. Usage: scripts/test-dbs.sh up|down
set -eu
case "${1:-up}" in
  up)
    docker run -d --rm --name rimble-mysql   -e MYSQL_ROOT_PASSWORD=rimble   -p 33306:3306 mysql:8.4
    docker run -d --rm --name rimble-mariadb -e MARIADB_ROOT_PASSWORD=rimble -p 33307:3306 mariadb:11.4
    docker run -d --rm --name rimble-pg      -e POSTGRES_PASSWORD=rimble     -p 35432:5432 postgres:18.6
    echo "waiting for servers..."
    for i in $(seq 1 60); do
      if docker exec rimble-mysql mysqladmin -uroot -primble ping >/dev/null 2>&1 \
        && docker exec rimble-mariadb mariadb-admin -uroot -primble ping >/dev/null 2>&1 \
        && docker exec rimble-pg pg_isready -U postgres >/dev/null 2>&1; then
        echo "ready"; exit 0
      fi
      sleep 2
    done
    echo "servers did not become ready" >&2; exit 1
    ;;
  down)
    docker stop rimble-mysql rimble-mariadb rimble-pg
    ;;
  *) echo "usage: $0 up|down" >&2; exit 2 ;;
esac
