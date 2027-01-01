{{- define "mica.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 50 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 50 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{/* 用法：include "mica.selector" (list . "api") */}}
{{- define "mica.selector" -}}
app.kubernetes.io/name: mica
app.kubernetes.io/instance: {{ (index . 0).Release.Name }}
app.kubernetes.io/component: {{ index . 1 }}
{{- end -}}

{{- define "mica.labels" -}}
{{ include "mica.selector" . }}
app.kubernetes.io/managed-by: {{ (index . 0).Release.Service }}
helm.sh/chart: {{ (index . 0).Chart.Name }}-{{ (index . 0).Chart.Version }}
{{- end -}}

{{- define "mica.secretName" -}}
{{- .Values.existingSecret | default (include "mica.fullname" .) -}}
{{- end -}}

{{- define "mica.image" -}}
{{- $root := index . 0 -}}
{{ $root.Values.image.registry }}/{{ index . 1 }}:{{ required "image.tag 必填，例如 v0.15.25" $root.Values.image.tag }}
{{- end -}}

{{/* 从浏览器地址取主机名；必须带 http:// 或 https:// */}}
{{- define "mica.host" -}}
{{- $url := urlParse (index . 0) -}}
{{- if not (and (has $url.scheme (list "http" "https")) $url.host (not (trimSuffix "/" $url.path))) -}}
{{- fail (printf "%s 必须是 http(s)://主机名，不带路径" (index . 1)) -}}
{{- end -}}
{{- regexReplaceAll ":[0-9]+$" $url.host "" -}}
{{- end -}}
