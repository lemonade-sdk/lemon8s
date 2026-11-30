{{- define "lemon8s.selectorLabels" -}}
app.kubernetes.io/name: lemon8s
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/component: lemonade
{{- end }}

{{- define "lemon8s.chartLabels" -}}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ .Chart.Name }}-{{ .Chart.Version | replace "+" "_" }}
{{- end }}

{{- define "lemon8s.labels" -}}
{{ include "lemon8s.selectorLabels" . }}
{{ include "lemon8s.chartLabels" . }}
{{- end }}

{{- define "lemon8s.containerSecurityContext" -}}
allowPrivilegeEscalation: false
readOnlyRootFilesystem: true
capabilities:
  drop:
    - ALL
{{- end }}

{{- define "lemon8s.env" -}}
- name: HOME
  value: /var/lib/lemonade
- name: LEMONADE_DEFAULTS_PATH
  value: /etc/lemonade/defaults.json
- name: LEMONADE_API_KEY
  valueFrom:
    secretKeyRef:
      name: {{ .Values.apiKey.existingSecret | default (printf "%s-api-key" .Release.Name) }}
      key: api-key
{{- end }}

{{- define "lemon8s.volumeMounts" -}}
- name: data
  mountPath: /var/lib/lemonade
- name: defaults
  mountPath: /etc/lemonade
  readOnly: true
- name: run
  mountPath: /run/lemonade
- name: tmp
  mountPath: /tmp
{{- end }}

{{- define "lemon8s.gatewaySelectorLabels" -}}
app.kubernetes.io/name: lemon8s
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/component: gateway
{{- end }}

{{- define "lemon8s.gatewayLabels" -}}
{{ include "lemon8s.gatewaySelectorLabels" . }}
{{ include "lemon8s.chartLabels" . }}
{{- end }}

{{- /* A Model's source and checkpoints, and a ModelDeployment's node and model, can't change, so
their names carry a hash of them: changing one in values makes new objects in place of the old. */}}
{{- define "lemon8s.modelObject" -}}
{{- $root := index . 0 }}
{{- $name := index . 1 }}
{{- $fixed := "" }}
{{- range $root.Values.models }}
{{- if eq .name $name }}
{{- $fixed = toJson (dict "source" (.source | default "huggingface") "checkpoints" .checkpoints) }}
{{- end }}
{{- end }}
{{- printf "%s-%s" $root.Release.Name (regexReplaceAll "[^a-z0-9.-]+" (lower $name) "-") | trunc 244 | trimSuffix "-" | trimSuffix "." }}-{{ sha256sum $fixed | trunc 8 }}
{{- end }}

{{- define "lemon8s.deploymentObject" -}}
{{- $root := index . 0 }}
{{- $engine := index . 1 }}
{{- $model := include "lemon8s.modelObject" (list $root $engine.model) }}
{{- printf "%s-%s-%s" $root.Release.Name $engine.name (sha256sum (printf "%s/%s" $root.Values.node $model) | trunc 8) }}
{{- end }}

{{- define "lemon8s.tlsSource" -}}
{{- $source := .Values.tls.source | default "auto" }}
{{- $certManager := .Capabilities.APIVersions.Has "cert-manager.io/v1" }}
{{- if eq $source "auto" }}
{{- $source = ternary "existing" (ternary "cert-manager" "chart" $certManager) (ne .Values.tls.existingSecret "") }}
{{- end }}
{{- if and (eq $source "existing") (not .Values.tls.existingSecret) }}
{{- fail "tls.source is existing, so set tls.existingSecret" }}
{{- end }}
{{- if and (ne $source "existing") .Values.tls.existingSecret }}
{{- fail (printf "tls.existingSecret is set, but tls.source is %s" $source) }}
{{- end }}
{{- if and (eq $source "cert-manager") (not $certManager) }}
{{- fail "tls.source is cert-manager, but the cluster doesn't serve cert-manager.io/v1" }}
{{- end }}
{{- $source }}
{{- end }}

{{- define "lemon8s.tlsSecret" -}}
{{- ternary .Values.tls.existingSecret (printf "%s-gateway-tls" .Release.Name) (eq (include "lemon8s.tlsSource" .) "existing") }}
{{- end }}
