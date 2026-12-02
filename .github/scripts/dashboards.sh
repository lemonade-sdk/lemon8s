#!/usr/bin/env bash
# Install Prometheus and Perses with the dashboards playbook's commands, as written, and check
# that each of the dashboard's queries, as Perses loaded it, answers through Perses as its panel
# needs: data for a graph, one number for a stat, and nothing for a table of what's wrong.
set -euo pipefail

tr -d '\r' < docs/playbooks/dashboards.md | sed -n '/^## Install Prometheus and Perses$/,/^## Open it$/p' |
  grep '^helm ' > "$RUNNER_TEMP/dashboards.sh"
[ "$(grep -c . "$RUNNER_TEMP/dashboards.sh")" = 3 ]
bash -e "$RUNNER_TEMP/dashboards.sh"
kubectl -n monitoring wait --for=create statefulset/prometheus-kube-prometheus-stack-prometheus --timeout=3m
kubectl -n monitoring rollout status statefulset/prometheus-kube-prometheus-stack-prometheus --timeout=5m
kubectl -n monitoring rollout status statefulset/perses --timeout=5m
kubectl -n monitoring rollout status daemonset/kube-prometheus-stack-prometheus-node-exporter --timeout=5m
kubectl -n monitoring port-forward svc/perses 18080:8080 >"$RUNNER_TEMP/port-forward-perses.log" 2>&1 &
perses=http://localhost:18080

for _ in $(seq 60); do
  curl -fs -o "$RUNNER_TEMP/dashboard.json" "$perses/api/v1/projects/lemonnetes/dashboards/lemonnetes" && break
  sleep 5
done
jq -r '.spec.panels | to_entries[] | .key as $panel | .value.spec.plugin.kind as $kind | .value.spec.queries[] | "\($panel)\t\($kind)\t\(.spec.plugin.spec.query)"' \
  "$RUNNER_TEMP/dashboard.json" | tr -d '\r' > "$RUNNER_TEMP/queries.tsv"
[ "$(grep -c . "$RUNNER_TEMP/queries.tsv")" = "$(grep -c '^ *query:' deploy/chart/lemonnetes/files/dashboard.yaml)" ]
prometheus=$perses/proxy/globaldatasources/prometheus/api/v1

# The tables of what's wrong list nothing on a healthy cluster, as CI's is once the stack is up.
empty='^(nodes-not-ready|engines-not-ready|pods-not-ready)$'
# A runner has no AMD GPU, so node-exporter's drm collector and Lemonade find none to report, and no sensors for
# hwmon's; and whether a container restarted within the hour depends on the run.
any='node_drm_|node_hwmon_|lemonade_vram_used_gb|kube_pod_container_status_restarts_total'

while IFS=$'\t' read -r panel kind query; do
  found=
  # Every metric a query reads must be one Prometheus knows, so an empty answer can't hide a misspelled name.
  if ! [[ $query =~ node_drm_|node_hwmon_|lemonade_vram_used_gb ]]; then
    grep -oE '\b(kube|node|l8s|lemonade)_[A-Za-z0-9_]+' <<< "$query" | sort -u > "$RUNNER_TEMP/metrics.txt"
    while read -r metric; do
      known=false
      for _ in $(seq 60); do
        for name in "$metric" "$(sed -E 's/_(bucket|count|sum|total)$//' <<< "$metric")"; do
          if curl -fsS -G --data-urlencode "metric=$name" "$prometheus/metadata" | jq -e '.data | length > 0' >/dev/null; then
            known=true
          fi
        done
        [ "$known" = true ] && break
        sleep 5
      done
      if [ "$known" != true ]; then
        echo "$panel: Prometheus knows no metric $metric"
        exit 1
      fi
    done < "$RUNNER_TEMP/metrics.txt"
  fi
  answered=false
  for _ in $(seq 60); do
    answer=$(curl -fsS --data-urlencode "query=${query//\$__rate_interval/1m}" "$prometheus/query") || answer='{}'
    if jq -e '.status == "success"' <<< "$answer" >/dev/null; then
      found=$(jq '.data.result | length' <<< "$answer" | tr -d '\r')
      if [[ $panel =~ $empty ]]; then
        [ "$found" = 0 ] && answered=true
      elif [ "$kind" = StatChart ]; then
        # A stat shows one number per query.
        [ "$found" = 1 ] && answered=true
      elif [ "$found" -gt 0 ] || [[ $query =~ $any ]]; then
        answered=true
      fi
      [ "$answered" = true ] && break
    fi
    sleep 5
  done
  if [ "$answered" != true ]; then
    echo "$panel: ${found:-no} series, not the shape its panel needs, for $query"
    exit 1
  fi
  echo "$panel: $found series for $query"
done < "$RUNNER_TEMP/queries.tsv"
