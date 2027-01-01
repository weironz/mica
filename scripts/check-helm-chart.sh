#!/usr/bin/env bash
# 校验 deploy/kubernetes/mica：lint、渲染两种形态，并确认缺必填项时直接报错。
set -euo pipefail
cd "$(dirname "$0")/.."
helm=${HELM:-helm}
if ! command -v "$helm" >/dev/null; then
  [ -z "${CI:-}" ] || { echo "helm is required in CI" >&2; exit 1; }
  echo "SKIPPED: helm not installed, chart not checked"; exit 0
fi
chart=deploy/kubernetes/mica
ok=(--set image.tag=v0.0.0 --set app.url=https://m.example.com --set objectStorage.publicUrl=https://s3.m.example.com)
external=(--set postgresql.enabled=false --set objectStorage.rustfs.enabled=false --set existingSecret=mine)
# 输出先存进变量再 grep：管道里的 grep -q 会让 helm 收到 SIGPIPE。
render() { "$helm" template mica "$chart" "$@" 2>&1; }

"$helm" lint --strict "$chart" "${ok[@]}" >/dev/null
bundled=$(render "${ok[@]}")
[ "$(grep -c '^kind: StatefulSet' <<<"$bundled")" = 2 ]
only_app=$(render "${ok[@]}" "${external[@]}")
! grep -qE '^kind: (StatefulSet|Secret)' <<<"$only_app"

# 副本数要真的生效，且滚动升级时不先停旧副本。
scaled=$(render "${ok[@]}" --set api.replicas=2,web.replicas=2)
[ "$(grep -c '^  replicas: 2$' <<<"$scaled")" = 2 ]
[ "$(grep -c 'maxUnavailable: 0' <<<"$scaled")" = 2 ]

# 数据库和对象存储镜像须与 compose 相同，避免两套部署各升各的。
for image in postgres rustfs/rustfs; do
  want=$(sed -n "s#^ *image: \($image:[^ ]*\)#\1#p" deploy/docker/docker-compose.yml)
  grep -qE "image: docker.io/(library/)?$want\$" <<<"$bundled" \
    || { echo "chart and docker-compose.yml disagree on $image (compose: $want)" >&2; exit 1; }
done

reject() { # <期望出现的文字> <参数…>
  local want=$1 out; shift
  if out=$(render "$@"); then echo "chart accepted bad values: $*" >&2; exit 1; fi
  grep -qF "$want" <<<"$out" || { echo "unexpected error for $*: $out" >&2; exit 1; }
}
reject "image.tag 必填" "${ok[@]}" --set image.tag=
reject "app.url 必须是" "${ok[@]}" --set app.url=m.example.com
reject "app.url 必须是" "${ok[@]}" --set app.url=https://m.example.com/mica
reject "objectStorage.publicUrl 必须是" "${ok[@]}" --set objectStorage.publicUrl=
reject "两个不同的主机名" "${ok[@]}" --set objectStorage.publicUrl=https://m.example.com
reject "postgresql.externalUrl" "${ok[@]}" --set postgresql.enabled=false
reject "accessKeyId" "${ok[@]}" --set objectStorage.rustfs.enabled=false
echo "helm chart ok"
